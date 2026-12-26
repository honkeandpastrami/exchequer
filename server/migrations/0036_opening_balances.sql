-- An opening balance belongs to its account (design §3.1): at most one per
-- commodity. In the ledger it's an adjustment with *Opening balances*, a
-- transaction with that one split, which this table ties to the account.
CREATE TABLE opening_balance (
    account_id     uuid NOT NULL REFERENCES account ON DELETE CASCADE,
    commodity_id   uuid NOT NULL REFERENCES commodity,
    transaction_id uuid NOT NULL UNIQUE REFERENCES transaction ON DELETE CASCADE,
    PRIMARY KEY (account_id, commodity_id)
);
CREATE TRIGGER keep_deleted AFTER DELETE ON opening_balance
    FOR EACH ROW EXECUTE FUNCTION keep_deleted_row();

SELECT migration_changes('split',
    '{transaction_id,position,from_counterparty_id,to_counterparty_id}');
SELECT migration_changes('transaction', '{version,updated_at}', adds => true);
SELECT migration_changes('balance_check', adds => true);

-- What the ledger says now, to compare at the end. An adjustment's
-- counterparty may change, so it's left out.
CREATE FUNCTION pg_temp.movements() RETURNS TABLE (movement jsonb)
LANGUAGE sql AS $$
    SELECT to_jsonb(s) - 'transaction_id' - 'position'
           || jsonb_build_object('date', t.date, 'description', t.description)
           || CASE WHEN c.id IS NULL THEN '{}'
                   ELSE '{"from_counterparty_id": null, "to_counterparty_id": null}' END::jsonb
    FROM split s
    JOIN transaction t ON t.id = s.transaction_id
    LEFT JOIN counterparty c ON c.id IN (s.from_counterparty_id, s.to_counterparty_id)
                            AND c.system IN ('opening_balances', 'reconciliation')
$$;
CREATE TEMP TABLE movements_before ON COMMIT DROP AS SELECT * FROM pg_temp.movements();
CREATE TEMP TABLE checks_before ON COMMIT DROP AS SELECT id FROM balance_check;

-- Until now adjustments could be entered along other splits: each gets a
-- transaction of its own, same date and description.
DO $$
DECLARE
    o   record;
    own uuid;
BEGIN
    FOR o IN
        SELECT s.transaction_id, s.position
        FROM split s
        JOIN counterparty c ON c.id IN (s.from_counterparty_id, s.to_counterparty_id)
        WHERE c.system IN ('opening_balances', 'reconciliation')
        ORDER BY s.transaction_id, s.position DESC
    LOOP
        CONTINUE WHEN (SELECT count(*) FROM split
                       WHERE transaction_id = o.transaction_id) = 1;
        own := gen_random_uuid();
        INSERT INTO transaction (id, date, description, notes, created_at, updated_at,
                                 import_batch_id)
            SELECT own, date, description, notes, created_at, updated_at, import_batch_id
            FROM transaction WHERE id = o.transaction_id;
        UPDATE split SET transaction_id = own, position = 0
            WHERE transaction_id = o.transaction_id AND position = o.position;
        -- Positions stay 0, 1, 2…: close the gap, in two steps so that no two
        -- splits ever share one.
        UPDATE split SET position = position + 1000
            WHERE transaction_id = o.transaction_id AND position > o.position;
        UPDATE split SET position = position - 1001
            WHERE transaction_id = o.transaction_id AND position > 1000;
        UPDATE transaction SET version = version + 1, updated_at = now()
            WHERE id = o.transaction_id;
    END LOOP;
END $$;

-- The earliest per account and commodity is the account's.
INSERT INTO opening_balance (account_id, commodity_id, transaction_id)
    SELECT DISTINCT ON (1, 2)
           COALESCE(s.from_account_id, s.to_account_id),
           CASE WHEN s.from_account_id IS NULL THEN s.to_commodity_id
                ELSE s.from_commodity_id END,
           t.id
    FROM split s
    JOIN transaction t ON t.id = s.transaction_id
    JOIN counterparty c ON c.id IN (s.from_counterparty_id, s.to_counterparty_id)
    WHERE c.system = 'opening_balances'
    ORDER BY 1, 2, t.date, t.created_at, t.id;

-- Any other corrected the balance later, which is what a reconciliation does:
-- it becomes one, same date and amount, on a balance check whose bank figure
-- is the ledger's balance that day. No balance changes.
WITH later AS (
    SELECT s.transaction_id, s.position
    FROM split s
    JOIN counterparty c ON c.id IN (s.from_counterparty_id, s.to_counterparty_id)
    WHERE c.system = 'opening_balances'
      AND NOT EXISTS (SELECT 1 FROM opening_balance o
                      WHERE o.transaction_id = s.transaction_id)
), relabeled AS (
    UPDATE split s
    SET from_counterparty_id = CASE WHEN s.from_account_id IS NULL THEN r.id END,
        to_counterparty_id = CASE WHEN s.to_account_id IS NULL THEN r.id END
    FROM later l, counterparty r
    WHERE s.transaction_id = l.transaction_id AND s.position = l.position
      AND r.system = 'reconciliation'
    RETURNING s.transaction_id,
              COALESCE(s.from_account_id, s.to_account_id) AS account_id,
              CASE WHEN s.from_account_id IS NULL THEN s.to_commodity_id
                   ELSE s.from_commodity_id END AS commodity_id
), touched AS (
    UPDATE transaction t SET version = version + 1, updated_at = now()
    FROM relabeled r WHERE t.id = r.transaction_id
)
INSERT INTO balance_check (id, account_id, commodity_id, date, balance, source)
SELECT gen_random_uuid(), d.account_id, d.commodity_id, d.date,
       (SELECT sum(CASE WHEN s.to_account_id = d.account_id
                             AND s.to_commodity_id = d.commodity_id
                        THEN s.to_quantity ELSE 0 END)
             - sum(CASE WHEN s.from_account_id = d.account_id
                             AND s.from_commodity_id = d.commodity_id
                        THEN s.from_quantity ELSE 0 END)
        FROM split s JOIN transaction t ON t.id = s.transaction_id
        WHERE t.date <= d.date
          AND d.account_id IN (s.from_account_id, s.to_account_id)),
       'user'
FROM (SELECT DISTINCT r.account_id, r.commodity_id, t.date
      FROM relabeled r JOIN transaction t ON t.id = r.transaction_id) d
WHERE NOT EXISTS (SELECT 1 FROM balance_check b
                  WHERE b.account_id = d.account_id
                    AND b.commodity_id = d.commodity_id
                    AND b.date = d.date);

-- Any difference cancels the upgrade, and so does a changed balance or balance
-- check (design §14.3).
DO $$
BEGIN
    IF EXISTS ((SELECT * FROM movements_before EXCEPT ALL SELECT * FROM pg_temp.movements())
               UNION ALL
               (SELECT * FROM pg_temp.movements() EXCEPT ALL SELECT * FROM movements_before)) THEN
        RAISE EXCEPTION 'opening balances: a transaction''s amount, date or labels would change';
    END IF;
    IF EXISTS (SELECT 1 FROM balance_check b
               WHERE NOT EXISTS (SELECT 1 FROM checks_before o WHERE o.id = b.id)
                 AND b.balance IS DISTINCT FROM
                     (SELECT COALESCE(sum(d.change), 0) FROM checked_balances d
                      WHERE d.account_id = b.account_id AND d.commodity_id = b.commodity_id
                        AND d.date <= b.date)) THEN
        RAISE EXCEPTION 'opening balances: a new balance check would not match the ledger';
    END IF;
    IF EXISTS (SELECT 1 FROM split s
               JOIN counterparty c ON c.id IN (s.from_counterparty_id, s.to_counterparty_id)
               WHERE c.system = 'opening_balances'
                 AND NOT EXISTS (SELECT 1 FROM opening_balance o
                                 WHERE o.transaction_id = s.transaction_id)) THEN
        RAISE EXCEPTION 'opening balances: one would not belong to its account';
    END IF;
END $$;
DROP FUNCTION pg_temp.movements();
