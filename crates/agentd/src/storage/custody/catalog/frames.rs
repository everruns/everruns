//! The exact source, framing and ordinal are durable before Raft enqueue.
//! An uncertain enqueue is never automatically reset or re-admitted.
use super::*;
use crate::state::Command;
use crate::types::LogId;
use sha2::{Digest, Sha256};

fn fragments(text: &str, max: usize, limit: usize) -> anyhow::Result<Vec<&str>> {
    anyhow::ensure!(
        (4..=1 << 20).contains(&max) && (1..=65536).contains(&limit) && !text.is_empty(),
        "invalid custody framing limits"
    );
    let mut pieces = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        anyhow::ensure!(pieces.len() < limit, "custody frame count exceeded");
        let mut end = rest.len().min(max);
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let (piece, tail) = rest.split_at(end);
        pieces.push(piece);
        rest = tail;
    }
    Ok(pieces)
}

fn digest(
    identity: ([u8; 16], i64, [u8; 12]),
    id: Uuid,
    source: [u8; 32],
    seq: u32,
    total: u32,
    at_ms: i64,
    data: &str,
) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"everruns.custody.frame.v1\0");
    hash.update(identity.0);
    hash.update(identity.1.to_le_bytes());
    hash.update(identity.2);
    hash.update(id.as_bytes());
    hash.update(source);
    hash.update(seq.to_le_bytes());
    hash.update(total.to_le_bytes());
    hash.update(at_ms.to_le_bytes());
    hash.update((data.len() as u64).to_le_bytes());
    hash.update(data.as_bytes());
    hash.finalize().into()
}

struct Frame<'a> {
    id: Uuid,
    seq: u32,
    total: u32,
    at_ms: i64,
    data: &'a str,
}
impl<'a> Frame<'a> {
    fn of(command: &'a Command) -> anyhow::Result<Self> {
        let Command::Part {
            id,
            seq,
            total,
            at_ms,
            data,
        } = command
        else {
            anyhow::bail!("custody enqueue requires a framed command");
        };
        Ok(Self {
            id: *id,
            seq: *seq,
            total: *total,
            at_ms: *at_ms,
            data,
        })
    }
}

impl Gate {
    pub(in crate::storage::custody) fn frame_identity(
        &self,
    ) -> anyhow::Result<([u8; 16], i64, [u8; 12])> {
        let (store, epoch) = self.identity()?;
        let scope = self
            .scope
            .ok_or_else(|| anyhow::anyhow!("custody frame producer has no stream scope"))?;
        Ok((store, epoch, scope))
    }

    /// Preparation remains non-admitted if this step fails or is interrupted.
    /// It can expire normally; no data pin or dispatch follows an unsealed row.
    pub(in crate::storage::custody) fn seal_frames(
        &mut self,
        intent: &Intent,
        json: &str,
        part_bytes: usize,
        at_ms: i64,
        max_frames: usize,
    ) -> anyhow::Result<u32> {
        self.require_live_writes()?;
        anyhow::ensure!(
            <[u8; 32]>::from(Sha256::digest(json.as_bytes())) == intent.source,
            "custody source binding differs"
        );
        let identity = self.frame_identity()?;
        let parts = fragments(json, part_bytes, max_frames)?;
        let total = u32::try_from(parts.len())?;
        let tx = self
            .db
            .transaction_with_behavior(sqlite::TransactionBehavior::Immediate)?;
        let changed = tx.execute("UPDATE intents SET frame_count=?3,frame_at=?4 WHERE id=?1 AND source=?2 AND phase=0 AND frame_count=0 AND store=?5 AND epoch=?6 AND scope=?7", params![intent.id.as_bytes(), &intent.source, total, at_ms, &identity.0, identity.1, &identity.2])?;
        anyhow::ensure!(changed == 1, "custody preparation cannot be framed");
        for (seq, data) in parts.iter().enumerate() {
            let sha256 = digest(
                identity,
                intent.id,
                intent.source,
                seq as u32,
                total,
                at_ms,
                data,
            );
            tx.execute(
                "INSERT INTO frames(intent,seq,sha256,bytes) VALUES(?1,?2,?3,?4)",
                params![
                    intent.id.as_bytes(),
                    seq as u32,
                    &sha256,
                    u32::try_from(data.len())?
                ],
            )?;
        }
        tx.commit()?;
        Ok(total)
    }

    /// Bind an archived Assembly prefix to this stream's exact admitted
    /// parent, including every frame boundary. Counts alone are not evidence
    /// that an arbitrary raw string has a complete typed dependency closure.
    pub(in crate::storage::custody) fn assembly_witness(
        &self,
        id: Uuid,
        assembly: &crate::state::Assembly,
        through: u64,
    ) -> anyhow::Result<[u8; 32]> {
        let identity = self.frame_identity()?;
        let (source,total,next,at,phase):(Vec<u8>,u32,u32,i64,i64)=self.db.query_row(
            "SELECT source,frame_count,next_frame,frame_at,phase FROM intents WHERE id=?1 AND scope=?2 AND store=?3 AND epoch=?4",
            params![id.as_bytes(),&identity.2,&identity.0,identity.1],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))?;
        anyhow::ensure!(
            matches!(phase, 1..=4)
                && assembly.next > 0
                && assembly.next < assembly.total
                && assembly.total == total
                && assembly.next <= next
                && assembly.at_ms == at,
            "assembly parent differs"
        );
        let source = source
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid parent source hash"))?;
        let mut query = self.db.prepare(
            "SELECT seq,sha256,bytes,assigned FROM frames WHERE intent=?1 AND seq<?2 ORDER BY seq",
        )?;
        let mut rows = query.query(params![id.as_bytes(), assembly.next])?;
        let mut offset = 0;
        let mut seq = 0;
        while let Some(row) = rows.next()? {
            let expected_seq: u32 = row.get(0)?;
            let hash: Vec<u8> = row.get(1)?;
            let bytes: u32 = row.get(2)?;
            let assigned: Option<Vec<u8>> = row.get(3)?;
            let assigned =
                assigned.ok_or_else(|| anyhow::anyhow!("assembly frame has no WAL identity"))?;
            anyhow::ensure!(
                assigned.len() == 24 && u64::from_le_bytes(assigned[16..].try_into()?) <= through,
                "assembly exceeds snapshot boundary"
            );
            let end = offset + bytes as usize;
            let text = assembly
                .data
                .get(offset..end)
                .ok_or_else(|| anyhow::anyhow!("assembly frame boundary differs"))?;
            anyhow::ensure!(
                seq == expected_seq
                    && hash.as_slice() == digest(identity, id, source, seq, total, at, text),
                "assembly frame identity differs"
            );
            offset = end;
            seq += 1;
        }
        anyhow::ensure!(
            seq == assembly.next && offset == assembly.data.len(),
            "assembly prefix is incomplete"
        );
        Ok(Sha256::digest(assembly.data.as_bytes()).into())
    }

    /// Commit a whole batch's admission atomically while retaining this Gate
    /// through the actual client_write_ff enqueue. This is not the dispatch.
    pub(in crate::storage::custody) fn admit_frames(
        &mut self,
        parts: &[Command],
        now_ms: i64,
    ) -> anyhow::Result<()> {
        self.require_live_writes()?;
        anyhow::ensure!(
            !parts.is_empty() && parts.len() <= 1024,
            "custody batch size exceeded"
        );
        let identity = self.frame_identity()?;
        let tx = self
            .db
            .transaction_with_behavior(sqlite::TransactionBehavior::Immediate)?;
        for command in parts {
            let frame = Frame::of(command)?;
            let (source, expected, count, next, at, phase): (Vec<u8>, Vec<u8>, u32, u32, i64, i64) = tx.query_row(
                "SELECT i.source,f.sha256,i.frame_count,i.next_frame,i.frame_at,i.phase FROM intents i JOIN frames f ON f.intent=i.id JOIN metadata m ON i.store=m.store AND i.epoch=m.epoch WHERE i.id=?1 AND f.seq=?2 AND i.scope=?3",
                params![frame.id.as_bytes(), frame.seq, &identity.2], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?)),
            ).optional()?.ok_or_else(|| anyhow::anyhow!("custody frame is not prepared"))?;
            let source = source
                .try_into()
                .map_err(|_| anyhow::anyhow!("invalid custody source binding"))?;
            anyhow::ensure!(
                (phase == 0 || phase == 1)
                    && frame.seq == next
                    && frame.total == count
                    && frame.at_ms == at
                    && expected.as_slice()
                        == digest(
                            identity,
                            frame.id,
                            source,
                            frame.seq,
                            frame.total,
                            frame.at_ms,
                            frame.data
                        ),
                "custody frame cannot be admitted"
            );
            tx.execute(
                "UPDATE intents SET phase=1,next_frame=next_frame+1,touched_at=?2 WHERE id=?1",
                params![frame.id.as_bytes(), now_ms],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Bind once to the actual local WAL identity. Replication may repeat that
    /// same log record; another index/term needs a fresh prepared intent. This
    /// must precede the corresponding durable local WAL append/ack.
    pub(in crate::storage::custody) fn bind_frame(
        &self,
        command: &Command,
        log: LogId,
    ) -> anyhow::Result<()> {
        self.require_live_writes()?;
        let identity = self.frame_identity()?;
        let frame = Frame::of(command)?;
        type AssignedFrame = (Vec<u8>, Vec<u8>, u32, u32, i64, i64, Option<Vec<u8>>);
        let (source, expected, count, next, at, phase, assigned): AssignedFrame = self.db.query_row(
            "SELECT i.source,f.sha256,i.frame_count,i.next_frame,i.frame_at,i.phase,f.assigned FROM intents i JOIN frames f ON f.intent=i.id JOIN metadata m ON i.store=m.store AND i.epoch=m.epoch WHERE i.id=?1 AND f.seq=?2 AND i.scope=?3",
            params![frame.id.as_bytes(), frame.seq, &identity.2], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?,row.get(6)?)),
        ).optional()?.ok_or_else(|| anyhow::anyhow!("custody frame is not admitted"))?;
        let source = source
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid custody source binding"))?;
        anyhow::ensure!(
            matches!(phase, 1..=4)
                && frame.seq < next
                && frame.total == count
                && frame.at_ms == at
                && expected.as_slice()
                    == digest(
                        identity,
                        frame.id,
                        source,
                        frame.seq,
                        frame.total,
                        frame.at_ms,
                        frame.data
                    ),
            "custody WAL frame differs"
        );
        let mut identity = Vec::with_capacity(24);
        identity.extend_from_slice(&log.leader_id.term.to_le_bytes());
        identity.extend_from_slice(&log.leader_id.node_id.to_le_bytes());
        identity.extend_from_slice(&log.index.to_le_bytes());
        if let Some(assigned) = assigned {
            anyhow::ensure!(
                assigned == identity,
                "custody frame already belongs to another log record"
            );
        } else {
            // Once fencing starts, no delayed/never-appended request may
            // acquire a WAL identity. Exact existing log replication remains
            // valid, including after custody transferred or was retired.
            anyhow::ensure!(phase == 1, "fenced frame cannot acquire a WAL identity");
            self.db.execute(
                "UPDATE frames SET assigned=?3 WHERE intent=?1 AND seq=?2",
                params![frame.id.as_bytes(), frame.seq, identity],
            )?;
        }
        Ok(())
    }
    /// One metadata fsync covers the actual append batch. This is called on
    /// the WAL's owned blocking mutation worker before writing any local bytes.
    pub(in crate::storage::custody) fn bind_entries(
        &self,
        entries: &[crate::types::Entry],
    ) -> anyhow::Result<()> {
        self.require_live_writes()?;
        self.identity()?;
        let tx = self.db.unchecked_transaction()?;
        anyhow::ensure!(entries.len() <= 4096, "custody WAL entry batch exceeded");
        for entry in entries {
            let mut remaining = 4096;
            if let openraft::EntryPayload::Normal(command) = &entry.payload {
                let mut seen = std::collections::BTreeSet::new();
                bind_command(self, command, entry.log_id, 0, &mut remaining, &mut seen)?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}

fn bind_command(
    gate: &Gate,
    command: &Command,
    log: LogId,
    depth: usize,
    remaining: &mut usize,
    seen: &mut std::collections::BTreeSet<(Uuid, u32)>,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        depth < 128 && *remaining > 0,
        "custody WAL command budget exceeded"
    );
    *remaining -= 1;
    match command {
        Command::Batch { commands } | Command::Chain { commands } => {
            for command in commands {
                bind_command(gate, command, log, depth + 1, remaining, seen)?;
            }
        }
        Command::Part { id, seq, .. } => {
            anyhow::ensure!(
                seen.insert((*id, *seq)),
                "duplicate custody frame within a WAL record"
            );
            gate.bind_frame(command, log)?;
        }
        // This one fixed-size upkeep command names only an acknowledged
        // position. Every other domain command, even one without pack refs
        // today, must use the prepared producer. In particular, reconstructing
        // typed maps/sets on a different replica must not give a supposedly
        // immutable WAL range different JSON bytes or an incomplete closure.
        Command::FeedAcked { .. } => {}
        _ => anyhow::bail!("domain commands require source-bound custody frames"),
    }
    Ok(())
}

#[cfg(test)]
mod tests;
