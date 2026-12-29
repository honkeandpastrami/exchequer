-- What's expected to be paid or received again and again: rent, a salary.
-- Transactions realize it, split by split; it never makes one.
CREATE TABLE recurring (
    id              uuid PRIMARY KEY,
    name            text NOT NULL CHECK (name <> '' AND length(name) <= 100),
    kind            text NOT NULL CHECK (kind IN ('expense', 'income')),
    commodity_id    uuid NOT NULL REFERENCES commodity,
    -- What's expected, oldest first: each amount holds from its day until the
    -- next one's. One a payment changed the price to (`amounts_paid`) holds
    -- from the due date after its day.
    amounts         numeric[] NOT NULL CHECK (cardinality(amounts) > 0 AND 0 < ALL (amounts)),
    amounts_from    date[] NOT NULL CHECK (cardinality(amounts_from) = cardinality(amounts)),
    amounts_paid    boolean[] NOT NULL CHECK (cardinality(amounts_paid) = cardinality(amounts)),
    -- The last due date whose payment they count: a new price paid for a
    -- later one adds to them.
    counted         date,
    -- An iCalendar recurrence rule, such as FREQ=MONTHLY;INTERVAL=2;BYDAY=1FR,
    -- from `first_due` on.
    rule            text NOT NULL CHECK (rule LIKE 'FREQ=%' AND length(rule) <= 200),
    first_due       date NOT NULL,
    -- Nothing is due after it.
    ends            date CHECK (ends >= first_due),
    -- What its payments are, usually.
    counterparty_id uuid REFERENCES counterparty,
    category_id     uuid REFERENCES category,
    purpose_id      uuid REFERENCES party,
    version         bigint NOT NULL DEFAULT 1
);
-- One that ends can share its name with the one after it.
CREATE UNIQUE INDEX recurring_name ON recurring (name) WHERE ends IS NULL;
CREATE TRIGGER keep_deleted AFTER DELETE ON recurring
    FOR EACH ROW EXECUTE FUNCTION keep_deleted_row();

ALTER TABLE split ADD COLUMN recurring_id uuid REFERENCES recurring;
CREATE INDEX split_recurring ON split (recurring_id) WHERE recurring_id IS NOT NULL;

-- In staging, one more label. As the others, it can name what the set will
-- create, so no foreign key.
ALTER TABLE staged_row
    ADD COLUMN recurring_id uuid,
    DROP CONSTRAINT staged_row_chosen_check,
    ADD CONSTRAINT staged_row_chosen_check
        CHECK (chosen <@ ARRAY['counterparty', 'category', 'purpose', 'recurring']),
    DROP CONSTRAINT staged_row_agent_fields_check,
    ADD CONSTRAINT staged_row_agent_fields_check
        CHECK (agent_fields <@ '{decision,description,tags,counterparty,category,purpose,recurring,splits}');
ALTER TABLE staged_split ADD COLUMN recurring_id uuid;
ALTER TABLE staged_suggestion
    ADD COLUMN recurring_id uuid REFERENCES recurring ON DELETE CASCADE,
    DROP CONSTRAINT staged_suggestion_label_check,
    ADD CONSTRAINT staged_suggestion_label_check
        CHECK (label IN ('counterparty', 'category', 'purpose', 'recurring')),
    ADD CHECK (label = 'recurring' OR recurring_id IS NULL);
ALTER TABLE suggestion_outcome
    DROP CONSTRAINT suggestion_outcome_label_check,
    ADD CONSTRAINT suggestion_outcome_label_check
        CHECK (label IN ('account', 'counterparty', 'category', 'purpose', 'decision', 'recurring'));
ALTER TABLE staged_change
    DROP CONSTRAINT staged_change_entity_check,
    ADD CONSTRAINT staged_change_entity_check
        CHECK (entity IN ('party', 'commodity', 'price', 'account', 'category', 'counterparty',
                          'tag', 'recurring', 'transaction', 'balance_check', 'settlement'));

CREATE OR REPLACE FUNCTION forget_staged(gone uuid, set_id uuid DEFAULT NULL)
RETURNS void LANGUAGE sql AS $$
    UPDATE staged_row SET
        counterparty_id = NULLIF(counterparty_id, gone),
        transfer_account_id = NULLIF(transfer_account_id, gone),
        category_id = NULLIF(category_id, gone),
        purpose_id = NULLIF(purpose_id, gone),
        recurring_id = NULLIF(recurring_id, gone)
    WHERE gone IN (counterparty_id, transfer_account_id, category_id, purpose_id, recurring_id)
      AND (set_id IS NULL OR import_id = set_id);
    UPDATE staged_split SET
        counterparty_id = NULLIF(counterparty_id, gone),
        transfer_account_id = NULLIF(transfer_account_id, gone),
        category_id = NULLIF(category_id, gone),
        purpose_id = NULLIF(purpose_id, gone),
        recurring_id = NULLIF(recurring_id, gone)
    WHERE gone IN (counterparty_id, transfer_account_id, category_id, purpose_id, recurring_id)
      AND (set_id IS NULL OR import_id = set_id);
    UPDATE staged_statement SET account_id = NULL, confirmed = false
    WHERE account_id = gone AND (set_id IS NULL OR import_id = set_id);
    UPDATE staged_statement SET suggested_account_id = NULL, account_suggester_id = NULL,
                                account_confidence = NULL, account_reason = NULL
    WHERE suggested_account_id = gone AND (set_id IS NULL OR import_id = set_id);
$$;
CREATE TRIGGER forget_staged AFTER DELETE ON recurring
    FOR EACH ROW EXECUTE FUNCTION forget_staged_row();
