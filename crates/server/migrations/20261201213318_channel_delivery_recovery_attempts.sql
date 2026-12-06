-- channel_delivery_recovery_attempts
--
-- Recovery of a pending channel delivery gives up instead of retrying forever.
-- On 2026-12-01 one delivery's replay ran each API server out of memory at
-- boot; its lease then passed to the next server, which died the same way.
-- Each claim counts an attempt; after too many, or once the row is old, the
-- row is marked abandoned and kept (rows are never deleted for this).
ALTER TABLE channel_pending_deliveries
    ADD COLUMN recovery_attempts INTEGER NOT NULL DEFAULT 0,
    ADD COLUMN abandoned_at TIMESTAMPTZ;
