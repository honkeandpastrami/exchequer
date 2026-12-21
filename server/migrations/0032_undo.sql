-- Undo (design §3.1): any delete, and any edit of a transaction, can be
-- undone for a while (EXCHEQUER_UNDO_DAYS), then what it removed is erased.
--
-- An operation is everything one request changed: the audit log entries and
-- deleted rows written in one database transaction, which `xact` names.
ALTER TABLE audit_log ADD COLUMN xact bigint;
-- Earlier entries each count as an operation of their own; negative, so
-- they never meet a real transaction ID.
UPDATE audit_log a SET xact = -r.n
    FROM (SELECT id, row_number() OVER (ORDER BY id) AS n FROM audit_log) r
    WHERE a.id = r.id;
ALTER TABLE audit_log
    ALTER COLUMN xact SET DEFAULT txid_current(),
    ALTER COLUMN xact SET NOT NULL;
CREATE INDEX audit_log_xact ON audit_log (xact);
CREATE INDEX audit_log_at ON audit_log (at);

-- Every row a delete removes, as it was, so undoing the delete can put it
-- back exactly: the entity's own row and those that went with it (a
-- transaction's splits, tags, references and bank-row fingerprints; an
-- account's numbers and checks; a commodity's prices).
CREATE TABLE deleted_row (
    id         bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    xact       bigint NOT NULL DEFAULT txid_current(),
    at         timestamptz NOT NULL DEFAULT now(),
    table_name text NOT NULL,
    row        jsonb NOT NULL
);
CREATE INDEX deleted_row_xact ON deleted_row (xact);
CREATE INDEX deleted_row_at ON deleted_row (at);

-- With arguments (parent table, column naming it), only rows deleted
-- along with their parent: a transaction's splits are also replaced on every
-- edit, which undoes differently (from the audit log).
CREATE FUNCTION keep_deleted_row() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    parent_gone boolean;
BEGIN
    IF TG_NARGS = 2 THEN
        EXECUTE format('SELECT NOT EXISTS (SELECT 1 FROM %I WHERE id = ($1).%I)',
                       TG_ARGV[0], TG_ARGV[1])
            INTO parent_gone USING OLD;
        IF NOT parent_gone THEN
            RETURN NULL;
        END IF;
    END IF;
    INSERT INTO deleted_row (table_name, row) VALUES (TG_TABLE_NAME, to_jsonb(OLD));
    RETURN NULL;
END
$$;

CREATE TRIGGER keep_deleted AFTER DELETE ON party
    FOR EACH ROW EXECUTE FUNCTION keep_deleted_row();
CREATE TRIGGER keep_deleted AFTER DELETE ON commodity
    FOR EACH ROW EXECUTE FUNCTION keep_deleted_row();
CREATE TRIGGER keep_deleted AFTER DELETE ON price
    FOR EACH ROW EXECUTE FUNCTION keep_deleted_row();
CREATE TRIGGER keep_deleted AFTER DELETE ON account
    FOR EACH ROW EXECUTE FUNCTION keep_deleted_row();
CREATE TRIGGER keep_deleted AFTER DELETE ON account_number
    FOR EACH ROW EXECUTE FUNCTION keep_deleted_row();
CREATE TRIGGER keep_deleted AFTER DELETE ON balance_check
    FOR EACH ROW EXECUTE FUNCTION keep_deleted_row();
CREATE TRIGGER keep_deleted AFTER DELETE ON category
    FOR EACH ROW EXECUTE FUNCTION keep_deleted_row();
CREATE TRIGGER keep_deleted AFTER DELETE ON counterparty
    FOR EACH ROW EXECUTE FUNCTION keep_deleted_row();
CREATE TRIGGER keep_deleted AFTER DELETE ON tag
    FOR EACH ROW EXECUTE FUNCTION keep_deleted_row();
CREATE TRIGGER keep_deleted AFTER DELETE ON import_batch
    FOR EACH ROW EXECUTE FUNCTION keep_deleted_row();
CREATE TRIGGER keep_deleted AFTER DELETE ON transaction
    FOR EACH ROW EXECUTE FUNCTION keep_deleted_row();
CREATE TRIGGER keep_deleted AFTER DELETE ON split
    FOR EACH ROW EXECUTE FUNCTION keep_deleted_row('transaction', 'transaction_id');
CREATE TRIGGER keep_deleted AFTER DELETE ON transaction_tag
    FOR EACH ROW EXECUTE FUNCTION keep_deleted_row('transaction', 'transaction_id');
CREATE TRIGGER keep_deleted AFTER DELETE ON transaction_external_ref
    FOR EACH ROW EXECUTE FUNCTION keep_deleted_row('transaction', 'transaction_id');
CREATE TRIGGER keep_deleted AFTER DELETE ON import_fingerprint
    FOR EACH ROW EXECUTE FUNCTION keep_deleted_row('transaction', 'transaction_id');

-- Operations that were undone, and the operation that undid each.
CREATE TABLE undone_op (
    xact      bigint PRIMARY KEY,
    undo_xact bigint NOT NULL UNIQUE,
    token_id  uuid REFERENCES api_token,
    at        timestamptz NOT NULL DEFAULT now()
);
