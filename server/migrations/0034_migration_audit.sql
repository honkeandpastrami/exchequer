-- The record of every later migration, and what each may change (design
-- §14.3). The server runs them (crates/store/src/upgrade.rs); run any other
-- way, nothing is recorded and the functions below do nothing.

-- One upgrade: every migration pending when a release first starts.
CREATE TABLE upgrade (
    id       bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    at       timestamptz NOT NULL DEFAULT now(),
    release  text NOT NULL,
    -- The backup made before it.
    backup   text,
    failed   boolean NOT NULL DEFAULT false,
    -- Why it failed; erased with the undo data (EXCHEQUER_UNDO_DAYS).
    error    text,
    -- Times in a row it failed the same way.
    attempts integer NOT NULL DEFAULT 1,
    CHECK (failed OR error IS NULL)
);

-- One migration it ran. Never erased.
CREATE TABLE upgrade_migration (
    version     bigint PRIMARY KEY,
    upgrade_id  bigint NOT NULL REFERENCES upgrade,
    description text NOT NULL,
    -- What it said it would change: the calls of the functions below.
    declared    jsonb NOT NULL DEFAULT '[]',
    -- Changes per table: {"split": {"add": 1, "change": 2}}. NULL: it ran
    -- before anything was recorded.
    counts      jsonb
);
CREATE INDEX upgrade_migration_upgrade ON upgrade_migration (upgrade_id);

-- Every row a migration added, changed or deleted. Erased with the undo data.
CREATE TABLE upgrade_row (
    id         bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    version    bigint NOT NULL REFERENCES upgrade_migration,
    table_name text NOT NULL,
    -- `drop`: the values of a column or table about to be dropped.
    action     text NOT NULL CHECK (action IN ('add', 'change', 'delete', 'drop')),
    -- Its primary key, before the change.
    key        jsonb NOT NULL,
    -- For a change, only the columns that changed.
    before     jsonb,
    after      jsonb
);
CREATE INDEX upgrade_row_version ON upgrade_row (version, id);

-- The migration running now, if the server is running it.
CREATE FUNCTION current_migration() RETURNS bigint LANGUAGE sql STABLE AS
$$ SELECT NULLIF(current_setting('exchequer.migration', true), '')::bigint $$;

CREATE FUNCTION pick(row_ jsonb, columns text[]) RETURNS jsonb LANGUAGE sql IMMUTABLE AS
$$ SELECT COALESCE(jsonb_object_agg(c, row_ -> c), '{}') FROM unnest(columns) c $$;

-- A recorded row for showing: numbers as text, so no digit is lost on the way.
CREATE FUNCTION exact(row_ jsonb) RETURNS jsonb LANGUAGE sql IMMUTABLE AS $$
    SELECT jsonb_object_agg(key, CASE jsonb_typeof(value)
                                     WHEN 'number' THEN to_jsonb(value #>> '{}')
                                     ELSE value END)
    FROM jsonb_each(row_)
$$;

CREATE FUNCTION primary_key(table_ regclass) RETURNS text[] LANGUAGE sql STABLE AS $$
    SELECT COALESCE(array_agg(a.attname::text ORDER BY a.attnum), '{}')
    FROM pg_index i
    JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = ANY (i.indkey)
    WHERE i.indrelid = table_ AND i.indisprimary
$$;

-- On every table while a migration runs. Its arguments: the primary key.
CREATE FUNCTION record_migrated_row() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    old_row jsonb;
    new_row jsonb;
BEGIN
    IF TG_OP = 'TRUNCATE' THEN
        RAISE EXCEPTION 'TRUNCATE of % can''t be recorded: use DELETE', TG_TABLE_NAME;
    END IF;
    IF TG_OP <> 'INSERT' THEN old_row := to_jsonb(OLD); END IF;
    IF TG_OP <> 'DELETE' THEN new_row := to_jsonb(NEW); END IF;
    IF TG_OP = 'UPDATE' THEN
        -- As text: 1.0 and 1.00 are equal as jsonb.
        INSERT INTO upgrade_row (version, table_name, action, key, before, after)
        SELECT current_migration(), TG_TABLE_NAME, 'change', pick(old_row, TG_ARGV),
               jsonb_object_agg(o.key, o.value), jsonb_object_agg(o.key, new_row -> o.key)
        FROM jsonb_each(old_row) o
        WHERE o.value::text IS DISTINCT FROM (new_row -> o.key)::text
        HAVING count(*) > 0;
    ELSE
        INSERT INTO upgrade_row (version, table_name, action, key, before, after)
        VALUES (current_migration(), TG_TABLE_NAME,
                CASE TG_OP WHEN 'INSERT' THEN 'add' ELSE 'delete' END,
                pick(COALESCE(old_row, new_row), TG_ARGV), old_row, new_row);
    END IF;
    RETURN NULL;
END
$$;

-- What a migration says about itself. Any change it didn't declare cancels
-- the whole upgrade. Tables it creates need no declaration.

-- It changes these columns of this table's rows, adds rows, deletes rows.
CREATE FUNCTION migration_changes(table_name text, columns text[] DEFAULT '{}',
                                  adds boolean DEFAULT false, deletes boolean DEFAULT false)
RETURNS void LANGUAGE sql AS $$
    UPDATE upgrade_migration SET declared = declared || jsonb_build_object(
        'does', 'changes', 'table', $1, 'columns', to_jsonb($2), 'adds', $3, 'deletes', $4)
    WHERE version = current_migration()
$$;

-- It's about to drop, rename or retype this column (or, without one, drop or
-- rename the table): its values are recorded now.
CREATE FUNCTION migration_drops(table_name text, column_name text DEFAULT NULL)
RETURNS void LANGUAGE plpgsql AS $$
BEGIN
    IF current_migration() IS NULL THEN
        RETURN;
    END IF;
    UPDATE upgrade_migration SET declared = declared || jsonb_build_object(
        'does', 'drops', 'table', $1, 'column', $2)
    WHERE version = current_migration();
    EXECUTE format(
        'INSERT INTO upgrade_row (version, table_name, action, key, before)
         SELECT current_migration(), %1$L, ''drop'', pick(to_jsonb(t), %2$L), %3$s
         FROM %1$I t',
        $1, primary_key($1::regclass),
        CASE WHEN $2 IS NULL THEN 'to_jsonb(t)'
             ELSE format('jsonb_build_object(%1$L, t.%1$I)', $2) END);
END
$$;

-- This standard check would fail, and why that's right: it's skipped.
CREATE FUNCTION migration_expects(check_name text, reason text)
RETURNS void LANGUAGE plpgsql AS $$
BEGIN
    IF $1 NOT IN ('balances', 'balance_checks') THEN
        RAISE EXCEPTION 'no check called %', $1;
    END IF;
    UPDATE upgrade_migration SET declared = declared || jsonb_build_object(
        'does', 'expects', 'check', $1, 'reason', $2)
    WHERE version = current_migration();
END
$$;

-- What the standard checks compare before and after each migration. One that
-- reshapes these tables replaces the view: Postgres refuses to drop a column
-- a view uses.

-- What each day changed in each account's balance: the same on every day
-- exactly when every daily balance is. `account` is for messages.
CREATE VIEW checked_balances AS
    SELECT p.account_id, p.commodity_id, t.date, sum(p.quantity) AS change, a.name AS account
    FROM (SELECT transaction_id, from_account_id AS account_id,
                 from_commodity_id AS commodity_id, -from_quantity AS quantity FROM split
          UNION ALL
          SELECT transaction_id, to_account_id, to_commodity_id, to_quantity FROM split) p
    JOIN transaction t ON t.id = p.transaction_id
    JOIN account a ON a.id = p.account_id
    GROUP BY 1, 2, 3, 5
    HAVING sum(p.quantity) <> 0;

CREATE VIEW checked_balance_checks AS
    SELECT b.id, b.account_id, b.commodity_id, b.date, b.balance, a.name AS account
    FROM balance_check b JOIN account a ON a.id = b.account_id;
