-- A staged import becomes a set of changes, with or without a bank file, and
-- is committed whole.
ALTER TABLE staged_import
    ADD COLUMN title text CHECK (title <> '' AND length(title) <= 200),
    ALTER COLUMN file_sha256 DROP NOT NULL,
    ALTER COLUMN format DROP NOT NULL,
    ADD CONSTRAINT staged_import_file CHECK ((file_sha256 IS NULL) = (format IS NULL)
                                             AND (file_name IS NULL OR format IS NOT NULL)
                                             AND (title IS NOT NULL OR format IS NOT NULL));

-- A change to anything but the file's rows: what one thing will be. At most
-- one per thing, however many times it's edited before the commit.
CREATE TABLE staged_change (
    import_id uuid NOT NULL REFERENCES staged_import ON DELETE CASCADE,
    entity    text NOT NULL CHECK (entity IN ('party', 'commodity', 'price', 'account', 'category',
                                              'counterparty', 'tag', 'transaction',
                                              'balance_check', 'settlement')),
    -- Of a thing it creates too: what else is staged can refer to it.
    entity_id uuid NOT NULL,
    -- In the order they were first staged.
    position  integer NOT NULL,
    action    text NOT NULL CHECK (action IN ('create', 'update', 'delete')),
    -- The API request that makes it.
    body      jsonb,
    -- The version it changes: if there's another by the commit, it's refused.
    base      bigint,
    -- As the API shows it in the books, and as it will be.
    before    jsonb,
    after     jsonb,
    omitted   boolean NOT NULL DEFAULT false,
    -- Why it can't be committed, when last checked.
    problem   text,
    -- The agent that set it, unless a person has since.
    agent_id  uuid REFERENCES suggester,
    confirmed boolean NOT NULL DEFAULT false,
    PRIMARY KEY (import_id, entity, entity_id),
    CHECK ((body IS NULL) = (action = 'delete')),
    CHECK ((base IS NULL) = (action = 'create'))
);

-- Rows can refer to what their set will create, so no foreign keys: what's
-- deleted from the books is cleared by a trigger, as they did.
ALTER TABLE staged_row
    DROP CONSTRAINT staged_row_counterparty_id_fkey,
    DROP CONSTRAINT staged_row_transfer_account_id_fkey,
    DROP CONSTRAINT staged_row_category_id_fkey,
    DROP CONSTRAINT staged_row_purpose_id_fkey;
ALTER TABLE staged_split
    DROP CONSTRAINT staged_split_counterparty_id_fkey,
    DROP CONSTRAINT staged_split_transfer_account_id_fkey,
    DROP CONSTRAINT staged_split_category_id_fkey,
    DROP CONSTRAINT staged_split_purpose_id_fkey;
ALTER TABLE staged_statement
    DROP CONSTRAINT staged_statement_account_id_fkey,
    DROP CONSTRAINT staged_statement_suggested_account_id_fkey;

-- Clears what refers to `gone` in one set, or in all of them.
CREATE FUNCTION forget_staged(gone uuid, set_id uuid DEFAULT NULL)
RETURNS void LANGUAGE sql AS $$
    UPDATE staged_row SET
        counterparty_id = NULLIF(counterparty_id, gone),
        transfer_account_id = NULLIF(transfer_account_id, gone),
        category_id = NULLIF(category_id, gone),
        purpose_id = NULLIF(purpose_id, gone)
    WHERE gone IN (counterparty_id, transfer_account_id, category_id, purpose_id)
      AND (set_id IS NULL OR import_id = set_id);
    UPDATE staged_split SET
        counterparty_id = NULLIF(counterparty_id, gone),
        transfer_account_id = NULLIF(transfer_account_id, gone),
        category_id = NULLIF(category_id, gone),
        purpose_id = NULLIF(purpose_id, gone)
    WHERE gone IN (counterparty_id, transfer_account_id, category_id, purpose_id)
      AND (set_id IS NULL OR import_id = set_id);
    UPDATE staged_statement SET account_id = NULL, confirmed = false
    WHERE account_id = gone AND (set_id IS NULL OR import_id = set_id);
    UPDATE staged_statement SET suggested_account_id = NULL, account_suggester_id = NULL,
                                account_confidence = NULL, account_reason = NULL
    WHERE suggested_account_id = gone AND (set_id IS NULL OR import_id = set_id);
$$;
CREATE FUNCTION forget_staged_row() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM forget_staged(OLD.id);
    RETURN NULL;
END
$$;
CREATE TRIGGER forget_staged AFTER DELETE ON counterparty
    FOR EACH ROW EXECUTE FUNCTION forget_staged_row();
CREATE TRIGGER forget_staged AFTER DELETE ON account
    FOR EACH ROW EXECUTE FUNCTION forget_staged_row();
CREATE TRIGGER forget_staged AFTER DELETE ON category
    FOR EACH ROW EXECUTE FUNCTION forget_staged_row();
CREATE TRIGGER forget_staged AFTER DELETE ON party
    FOR EACH ROW EXECUTE FUNCTION forget_staged_row();

-- Which operation recorded each bank row, so undoing it removes those that
-- matched a transaction already there too.
ALTER TABLE import_fingerprint ADD COLUMN xact bigint;
ALTER TABLE import_fingerprint ALTER COLUMN xact SET DEFAULT txid_current();
ALTER TABLE imported_row ADD COLUMN xact bigint;
ALTER TABLE imported_row ALTER COLUMN xact SET DEFAULT txid_current();
