-- Cash (design §3.1): a built-in counterparty for cash withdrawn or
-- deposited, known by `system`, never by its name.

-- Cash isn't an account. Nothing here changes an account: change each one
-- this lists to another kind first ("other" for a wallet), and until then
-- this stops.
DO $$
DECLARE
    cash text;
BEGIN
    SELECT string_agg(name, ', ' ORDER BY name) INTO cash FROM account WHERE kind = 'cash';
    IF cash IS NOT NULL THEN
        RAISE EXCEPTION 'accounts of kind cash: %; change them to another kind', cash;
    END IF;
END $$;
ALTER TABLE account DROP CONSTRAINT account_kind_check;
ALTER TABLE account ADD CONSTRAINT account_kind_check CHECK (kind IN
    ('checking', 'savings', 'credit_card', 'brokerage', 'mortgage', 'other'));

-- Names are unique among your own counterparties only: one may share a
-- built-in's name ("Cash") and stays what it is.
ALTER TABLE counterparty DROP CONSTRAINT counterparty_name_key;
CREATE UNIQUE INDEX counterparty_name_key ON counterparty (name) WHERE system IS NULL;

ALTER TABLE counterparty DROP CONSTRAINT counterparty_system_check;
ALTER TABLE counterparty ADD CONSTRAINT counterparty_system_check
    CHECK (system IN ('opening_balances', 'reconciliation', 'cash'));
INSERT INTO counterparty (id, name, system) VALUES (gen_random_uuid(), 'Cash', 'cash');
