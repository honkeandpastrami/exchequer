-- Every *Reconciliation* adjustment is undone from its balance check (design
-- §7.1). Those entered by hand, or whose check was deleted without them, get
-- one: on their day, the bank's figure being the ledger's balance then. No
-- balance changes.
SELECT migration_changes('balance_check', adds => true);

CREATE TEMP TABLE check_before ON COMMIT DROP AS SELECT id FROM balance_check;

INSERT INTO balance_check (id, account_id, commodity_id, date, balance, source)
SELECT gen_random_uuid(), o.account_id, o.commodity_id, o.date,
       (SELECT COALESCE(sum(CASE WHEN s.to_account_id = o.account_id
                                  AND s.to_commodity_id = o.commodity_id
                                 THEN s.to_quantity ELSE 0 END)
                      - sum(CASE WHEN s.from_account_id = o.account_id
                                  AND s.from_commodity_id = o.commodity_id
                                 THEN s.from_quantity ELSE 0 END), 0)
        FROM split s JOIN transaction t ON t.id = s.transaction_id
        WHERE t.date <= o.date
          AND o.account_id IN (s.from_account_id, s.to_account_id)),
       'user'
FROM (
    SELECT DISTINCT a.id AS account_id, t.date,
           CASE WHEN a.id = s.from_account_id THEN s.from_commodity_id
                ELSE s.to_commodity_id END AS commodity_id
    FROM split s
    JOIN transaction t ON t.id = s.transaction_id
    JOIN counterparty c ON c.id IN (s.from_counterparty_id, s.to_counterparty_id)
    JOIN account a ON a.id IN (s.from_account_id, s.to_account_id)
    WHERE c.system = 'reconciliation'
) o
WHERE NOT EXISTS (
    SELECT 1 FROM balance_check b
    WHERE b.account_id = o.account_id
      AND b.commodity_id = o.commodity_id
      AND b.date = o.date
);

-- Read back what was added, summing the ledger another way. Anything off
-- stops here and undoes all of the above.
DO $$
DECLARE
    wrong text;
BEGIN
    SELECT string_agg(format('%s on %s: %s, ledger %s', a.name, b.date, b.balance, l.balance),
                      '; ' ORDER BY b.date) INTO wrong
    FROM balance_check b
    JOIN account a ON a.id = b.account_id
    CROSS JOIN LATERAL (
        SELECT COALESCE(sum(leg.quantity), 0) AS balance
        FROM (SELECT transaction_id, to_account_id AS account_id,
                     to_commodity_id AS commodity_id, to_quantity AS quantity FROM split
              UNION ALL
              SELECT transaction_id, from_account_id, from_commodity_id, -from_quantity
              FROM split) leg
        JOIN transaction t ON t.id = leg.transaction_id
        WHERE leg.account_id = b.account_id
          AND leg.commodity_id = b.commodity_id
          AND t.date <= b.date
    ) l
    WHERE b.id NOT IN (SELECT id FROM check_before) AND b.balance <> l.balance;
    IF wrong IS NOT NULL THEN
        RAISE EXCEPTION 'balance checks that differ from the ledger: %', wrong;
    END IF;

    SELECT string_agg(DISTINCT s.transaction_id::text, ', ') INTO wrong
    FROM split s
    JOIN transaction t ON t.id = s.transaction_id
    JOIN counterparty c ON c.id IN (s.from_counterparty_id, s.to_counterparty_id)
    WHERE c.system = 'reconciliation'
      AND (SELECT count(*) FROM balance_check b
           WHERE b.account_id = COALESCE(s.from_account_id, s.to_account_id)
             AND b.commodity_id = CASE WHEN s.from_account_id IS NULL THEN s.to_commodity_id
                                       ELSE s.from_commodity_id END
             AND b.date = t.date) = 0;
    IF wrong IS NOT NULL THEN
        RAISE EXCEPTION 'reconciliations still without a balance check: %', wrong;
    END IF;

    SELECT string_agg(format('%s on %s', a.name, b.date), '; ') INTO wrong
    FROM balance_check b
    JOIN account a ON a.id = b.account_id
    WHERE b.id NOT IN (SELECT id FROM check_before)
      AND EXISTS (SELECT 1 FROM balance_check o
                  WHERE o.id <> b.id AND o.account_id = b.account_id
                    AND o.commodity_id = b.commodity_id AND o.date = b.date);
    IF wrong IS NOT NULL THEN
        RAISE EXCEPTION 'balance checks added where there was one: %', wrong;
    END IF;
END $$;
