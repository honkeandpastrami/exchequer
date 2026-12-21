-- A transaction's earlier versions are its audit log entries (each keeps the
-- transaction before and after the change), so any one can be restored
-- (design §3.1). A delete also loses the transaction's bank-row
-- fingerprints, which aren't part of it: they're kept here, with the entry
-- that recorded the delete, so restoring it re-links its bank rows.
CREATE TABLE deleted_fingerprint (
    audit_id    uuid NOT NULL REFERENCES audit_log,
    -- No foreign key: the account may go later, and the fingerprint with it.
    account_id  uuid NOT NULL,
    fingerprint text NOT NULL CHECK (fingerprint <> ''),
    PRIMARY KEY (audit_id, account_id, fingerprint)
);

-- The deleted transactions, newest first.
CREATE INDEX audit_log_deletes ON audit_log (entity, id) WHERE action = 'delete';
