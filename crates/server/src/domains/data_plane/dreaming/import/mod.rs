//! One-way import after the old owner is fenced. Every opaque source row has
//! a transactional receipt. Shared Memory budgets add reservations once across
//! sessions; a retry or crash cannot reset or double-charge those reservations.
use super::*;
use serde::Deserialize;
#[derive(Deserialize)]
struct Page {
    rows: Vec<(String, everruns_core::dreaming::DreamStateRow)>,
    next: Option<String>,
    frozen: bool,
}
pub(super) async fn retained(
    cp: &ControlPlane,
    plane: &SessionPlane,
    org: i64,
    session: SessionId,
) -> anyhow::Result<()> {
    let mut after = None::<String>;
    loop {
        let query = after
            .as_ref()
            .map(|after| {
                format!(
                    "after={}",
                    url::form_urlencoded::byte_serialize(after.as_bytes()).collect::<String>()
                )
            })
            .unwrap_or_default();
        let value = plane
            .plane
            .session_read(
                &plane.org,
                session,
                &everruns_contracts::session_commands::RETAINED_STATE,
                &query,
            )
            .await?;
        let page: Page = serde_json::from_value(value)?;
        anyhow::ensure!(
            page.frozen && page.rows.len() <= 16,
            "retained maintenance state is not frozen or bounded"
        );
        let mut retired = Vec::new();
        for (key, row) in page.rows {
            anyhow::ensure!(
                key.len() <= 512
                    && row.value.len() <= 1024 * 1024
                    && row.session_id.is_none_or(|id| id == session),
                "invalid retained maintenance row"
            );
            import_row(cp, org, session, &key, &row).await?;
            retired.push((key, row.revision));
        }
        if !retired.is_empty() {
            plane
                .command(
                    &everruns_contracts::session_commands::RETAINED_STATE_RETIRE,
                    &serde_json::json!({"entries":retired}),
                )
                .await?;
        }
        match page.next {
            Some(next) if after.as_ref().is_none_or(|after| &next > after) => after = Some(next),
            Some(_) => anyhow::bail!("retained maintenance cursor did not advance"),
            None => return Ok(()),
        }
    }
}
async fn import_row(
    cp: &ControlPlane,
    org: i64,
    session: SessionId,
    key: &str,
    row: &everruns_core::dreaming::DreamStateRow,
) -> anyhow::Result<()> {
    let encryption = cp.encryption()?;
    let mut tx = everruns_durable::begin_transaction(cp.db.background_pool()).await?;
    // Serialize a Memory scope shared by sessions even if its state did not
    // exist when both importers arrived. Keyed only by trusted org/source key.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
        .bind(format!("dreaming:{org}:{key}"))
        .execute(&mut *tx)
        .await?;
    let fresh=sqlx::query("INSERT INTO dp_dreaming_imports(session_id,state_key) VALUES($1,$2) ON CONFLICT DO NOTHING")
        .bind(session.uuid()).bind(key).execute(&mut *tx).await?.rows_affected()==1;
    if !fresh {
        everruns_durable::commit_transaction(tx).await?;
        return Ok(());
    }
    let old = sqlx::query(
        "SELECT value_encrypted FROM dreaming_state WHERE org_id=$1 AND key=$2 FOR UPDATE",
    )
    .bind(org)
    .bind(key)
    .fetch_optional(&mut *tx)
    .await?;
    let value = match old {
        Some(old) => {
            let old = encryption.decrypt_to_string(&old.get::<Vec<u8>, _>("value_encrypted"))?;
            if key.starts_with("budget:") {
                merge_budget(&old, &row.value)?
            } else {
                anyhow::ensure!(
                    old == row.value,
                    "retained maintenance conflicts with its current owner"
                );
                old
            }
        }
        None => row.value.clone(),
    };
    let encrypted = encryption.encrypt_string(&value)?;
    sqlx::query("INSERT INTO dreaming_state(org_id,key,revision,value_encrypted,session_id,due_at) VALUES($1,$2,1,$3,$4,$5) ON CONFLICT(org_id,key) DO UPDATE SET revision=dreaming_state.revision+1,value_encrypted=EXCLUDED.value_encrypted")
        .bind(org).bind(key).bind(encrypted).bind(row.session_id.map(|id|id.uuid())).bind(row.due_at).execute(&mut *tx).await?;
    everruns_durable::commit_transaction(tx).await?;
    Ok(())
}
fn merge_budget(old: &str, incoming: &str) -> anyhow::Result<String> {
    #[derive(Deserialize, serde::Serialize)]
    struct Budget {
        day: i64,
        runs: u32,
        reserved_usd: f64,
    }
    let mut old: Budget =
        serde_json::from_str(old).map_err(|_| anyhow::anyhow!("invalid protected scope budget"))?;
    let incoming: Budget = serde_json::from_str(incoming)
        .map_err(|_| anyhow::anyhow!("invalid protected scope budget"))?;
    anyhow::ensure!(
        old.reserved_usd.is_finite()
            && old.reserved_usd >= 0.0
            && incoming.reserved_usd.is_finite()
            && incoming.reserved_usd >= 0.0,
        "invalid retained scope budget"
    );
    if incoming.day > old.day {
        old = incoming;
    } else if incoming.day == old.day {
        old.runs = old.runs.saturating_add(incoming.runs);
        old.reserved_usd += incoming.reserved_usd;
    }
    anyhow::ensure!(
        old.reserved_usd.is_finite(),
        "retained scope budget overflow"
    );
    Ok(serde_json::to_string(&old)?)
}

/// Cursor, turn receipt and eligibility counter commit together. A crashed or
/// expired worker cannot replay earlier turns after a later turn was counted.
pub(super) async fn observed(
    cp: &ControlPlane,
    org: i64,
    session: SessionId,
    token: uuid::Uuid,
    sequence: i32,
    turn: &str,
) -> anyhow::Result<bool> {
    let mut tx = everruns_durable::begin_transaction(cp.db.background_pool()).await?;
    let row=sqlx::query("SELECT imported_turn FROM dp_dreaming_work WHERE session_id=$1 AND org_id=$2 AND lease_token=$3 AND leased_until>now() FOR UPDATE")
        .bind(session.uuid()).bind(org).bind(token).fetch_optional(&mut *tx).await?
        .ok_or_else(||anyhow::anyhow!("maintenance lease expired"))?;
    let marker: Option<String> = row.get("imported_turn");
    let fresh = sqlx::query(
        "INSERT INTO dp_dreaming_turns(session_id,turn_id) VALUES($1,$2) ON CONFLICT DO NOTHING",
    )
    .bind(session.uuid())
    .bind(turn)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if fresh && marker.is_none() {
        let key = format!("turns:{session}");
        let old = sqlx::query(
            "SELECT value_encrypted FROM dreaming_state WHERE org_id=$1 AND key=$2 FOR UPDATE",
        )
        .bind(org)
        .bind(&key)
        .fetch_optional(&mut *tx)
        .await?;
        let mut state = old
            .map(|row| {
                cp.encryption()?
                    .decrypt_to_string(&row.get::<Vec<u8>, _>("value_encrypted"))
            })
            .transpose()?
            .map(|value| {
                serde_json::from_str::<runner::DreamSessionState>(&value)
                    .map_err(|_| anyhow::anyhow!("invalid protected maintenance state"))
            })
            .transpose()?
            .unwrap_or_default();
        state.observed_turn = Some(turn.to_string());
        state.new_turns = Some(state.new_turns.unwrap_or(0).saturating_add(1));
        let encrypted = cp
            .encryption()?
            .encrypt_string(&serde_json::to_string(&state)?)?;
        sqlx::query("INSERT INTO dreaming_state(org_id,key,revision,value_encrypted,session_id) VALUES($1,$2,1,$3,$4) ON CONFLICT(org_id,key) DO UPDATE SET revision=dreaming_state.revision+1,value_encrypted=EXCLUDED.value_encrypted")
            .bind(org).bind(key).bind(encrypted).bind(session.uuid()).execute(&mut *tx).await?;
    }
    sqlx::query("UPDATE dp_dreaming_work SET after_sequence=GREATEST(after_sequence,$1),imported_turn=CASE WHEN imported_turn=$2 THEN NULL ELSE imported_turn END WHERE session_id=$3 AND org_id=$4 AND lease_token=$5")
        .bind(sequence).bind(turn).bind(session.uuid()).bind(org).bind(token).execute(&mut *tx).await?;
    everruns_durable::commit_transaction(tx).await?;
    Ok(fresh && marker.is_none())
}

/// Whether the import's turn marker is settled once the whole log was read.
///
/// The marker is the last turn the old owner counted. For a session moved from
/// v1 that turn can be part of the history that stayed in the control plane
/// (`moves::v1_history_end`), so the data plane's log never shows it. Every
/// turn of that log is then newer than the marker: they are counted here at
/// once, since `observed` only recorded them while the marker was open. A
/// marker found in neither history stays open.
pub(super) async fn settle_marker(
    cp: &ControlPlane,
    org: i64,
    session: SessionId,
    token: uuid::Uuid,
) -> anyhow::Result<bool> {
    let last_v1 =
        crate::domains::data_plane::moves::v1_history_end(cp.db.database(), session).await?;
    let mut tx = everruns_durable::begin_transaction(cp.db.background_pool()).await?;
    let row = sqlx::query("SELECT imported_turn FROM dp_dreaming_work WHERE session_id=$1 AND org_id=$2 AND lease_token=$3 AND leased_until>now() FOR UPDATE")
        .bind(session.uuid()).bind(org).bind(token).fetch_optional(&mut *tx).await?
        .ok_or_else(|| anyhow::anyhow!("maintenance lease expired"))?;
    let Some(marker) = row.get::<Option<String>, _>("imported_turn") else {
        return Ok(true);
    };
    let Some(last_v1) = last_v1 else {
        return Ok(false);
    };
    let in_v1: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM events WHERE session_id=$1 AND sequence<=$2 AND event_type=$3 AND data->>'turn_id'=$4)")
        .bind(session.uuid()).bind(last_v1).bind(everruns_core::TURN_COMPLETED).bind(&marker)
        .fetch_one(&mut *tx).await?;
    if !in_v1 {
        return Ok(false);
    }
    let turns: i64 =
        sqlx::query_scalar("SELECT count(*) FROM dp_dreaming_turns WHERE session_id=$1")
            .bind(session.uuid())
            .fetch_one(&mut *tx)
            .await?;
    if turns > 0 {
        // The marker came from this row, so it exists.
        let key = format!("turns:{session}");
        let old: Vec<u8> = sqlx::query_scalar(
            "SELECT value_encrypted FROM dreaming_state WHERE org_id=$1 AND key=$2 FOR UPDATE",
        )
        .bind(org)
        .bind(&key)
        .fetch_one(&mut *tx)
        .await?;
        let mut state: runner::DreamSessionState =
            serde_json::from_str(&cp.encryption()?.decrypt_to_string(&old)?)
                .map_err(|_| anyhow::anyhow!("invalid protected maintenance state"))?;
        let turns = u32::try_from(turns).unwrap_or(u32::MAX);
        state.new_turns = Some(state.new_turns.unwrap_or(0).saturating_add(turns));
        let encrypted = cp
            .encryption()?
            .encrypt_string(&serde_json::to_string(&state)?)?;
        sqlx::query("UPDATE dreaming_state SET revision=revision+1,value_encrypted=$3 WHERE org_id=$1 AND key=$2")
            .bind(org).bind(&key).bind(encrypted).execute(&mut *tx).await?;
    }
    sqlx::query("UPDATE dp_dreaming_work SET imported_turn=NULL WHERE session_id=$1 AND org_id=$2")
        .bind(session.uuid())
        .bind(org)
        .execute(&mut *tx)
        .await?;
    everruns_durable::commit_transaction(tx).await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retained_scope_reservations_add_and_never_roll_the_day_back() {
        let old = r#"{"day":10,"runs":2,"reserved_usd":0.5}"#;
        let same = r#"{"day":10,"runs":3,"reserved_usd":0.25}"#;
        let merged: Value = serde_json::from_str(&merge_budget(old, same).unwrap()).unwrap();
        assert_eq!(merged["runs"], 5);
        assert_eq!(merged["reserved_usd"], 0.75);
        let earlier = r#"{"day":9,"runs":99,"reserved_usd":100}"#;
        assert_eq!(
            serde_json::from_str::<Value>(&merge_budget(old, earlier).unwrap()).unwrap()["day"],
            10
        );
        assert!(merge_budget(old, r#"{"day":10,"runs":1,"reserved_usd":-1}"#).is_err());
    }
}

#[cfg(test)]
mod storage_tests;
