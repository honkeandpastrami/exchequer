-- A key is claimed before its request runs, so an identical request arriving
-- meanwhile waits for the first one's response instead of running too (§5).
-- A claim has no response yet.
ALTER TABLE idempotency_key ALTER COLUMN response_status DROP NOT NULL;
