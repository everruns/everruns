//! Bounded list transport for isolated retained-WAL qualification. Ordinary
//! callers retain their existing loader and exact decode/verification rules.
use super::{ListFault, Store};
use futures::TryStreamExt;
use object_store::{GetOptions, GetRange};

pub(super) fn decode(
    list: &crate::files::ListRef,
    bytes: &[u8],
) -> anyhow::Result<crate::files::StoredList> {
    use sha2::Digest;
    let fault =
        |why: String| anyhow::Error::new(ListFault(format!("workspace list {}: {why}", list.key)));
    if hex::encode(sha2::Sha256::digest(bytes)) != list.sha256 {
        return Err(fault("failed SHA-256 verification".into()));
    }
    // Lists stored before they held replies are a bare entry map.
    let stored = serde_json::from_slice::<crate::files::StoredList>(bytes)
        .or_else(|_| {
            serde_json::from_slice(bytes).map(|entries| crate::files::StoredList {
                entries,
                ops: Default::default(),
            })
        })
        .map_err(|e| fault(e.to_string()))?;
    if stored.entries.len() != list.count {
        return Err(fault(format!(
            "holds {} entries, not {}",
            stored.entries.len(),
            list.count
        )));
    }
    if list.last_op.is_some()
        && stored.ops.back().map(|(op, _)| op.as_str()) != list.last_op.as_deref()
    {
        return Err(fault("latest reply does not match".into()));
    }
    Ok(stored)
}
impl Store {
    pub(crate) async fn get_file_list_bounded(
        &self,
        list: &crate::files::ListRef,
        max_bytes: u64,
    ) -> anyhow::Result<(crate::files::StoredList, u64)> {
        anyhow::ensure!(
            (1..=(64 << 20)).contains(&max_bytes),
            "workspace qualification byte bound invalid"
        );
        let object = self
            .inner
            .get_opts(
                &self.key(&list.key),
                GetOptions {
                    range: Some(GetRange::Bounded(0..max_bytes + 1)),
                    ..Default::default()
                },
            )
            .await?;
        anyhow::ensure!(
            object.meta.size <= max_bytes
                && object.range.start == 0
                && object.range.end == object.meta.size,
            "workspace qualification object exceeds its bound or is incomplete"
        );
        let expected = object.meta.size;
        let mut stream = object.into_stream();
        let mut bytes = Vec::with_capacity(usize::try_from(expected)?);
        while let Some(chunk) = stream.try_next().await? {
            let length = bytes
                .len()
                .checked_add(chunk.len())
                .filter(|length| *length as u64 <= expected && *length as u64 <= max_bytes)
                .ok_or_else(|| {
                    anyhow::anyhow!("workspace qualification stream exceeds its bound")
                })?;
            bytes.extend_from_slice(&chunk);
            anyhow::ensure!(
                bytes.len() == length,
                "workspace qualification length differs"
            );
        }
        anyhow::ensure!(
            bytes.len() as u64 == expected,
            "workspace qualification stream is incomplete"
        );
        Ok((decode(list, &bytes)?, expected))
    }
}
