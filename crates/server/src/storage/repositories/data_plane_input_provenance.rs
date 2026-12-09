//! Immutable CP admission proofs: one exact ciphertext per input identity.
use super::Database;
use anyhow::Result;
use everruns_contracts::typed_id::{MessageId, SessionId};

impl Database {
    /// Return the first stamp for this exact full-envelope digest. A conflict
    /// never replaces a receipt; concurrent equivalent candidates return one
    /// winner. A same-org committed session must exist before external send.
    pub(crate) async fn dp_retain_input_provenance(
        &self,
        org: i64,
        session: SessionId,
        message: MessageId,
        binding: &[u8; 32],
        candidate: &[u8],
    ) -> Result<Option<Vec<u8>>> {
        anyhow::ensure!(
            !candidate.is_empty() && candidate.len() <= 64 * 1024,
            "input provenance stamp exceeds storage bound"
        );
        // This is a write-ahead proof for another journal, not a request effect:
        // its commit MUST survive an enclosing request's error/cancellation
        // after the DP accepted the input. TxPool would roll that proof back.
        Ok(sqlx::query_scalar(
            r#"
            INSERT INTO dp_input_provenance AS retained
                (org_id, session_id, message_id, envelope_digest, stamp_encrypted)
            SELECT $1, id, $3, $4, $5 FROM sessions
            WHERE org_id = $1 AND id = $2 AND deleted_at IS NULL
            ON CONFLICT (org_id, session_id, message_id) DO UPDATE
                SET stamp_encrypted = retained.stamp_encrypted
                WHERE retained.envelope_digest = EXCLUDED.envelope_digest
            RETURNING retained.stamp_encrypted
            "#,
        )
        .bind(org)
        .bind(session.uuid())
        .bind(message.uuid())
        .bind(binding.as_slice())
        .bind(candidate)
        .fetch_optional(self.pool.raw())
        .await?)
    }
}
