#!/bin/sh
# Backup and restore test (design §14.2): fill a scratch database, have the
# backup manager back it up, restore that into a second one, and check they
# match. Also checks the refusals, a failing backup and the limits.
#
# Needs a running Postgres reachable through the libpq variables (PGHOST,
# PGUSER), with pg_dump and pg_restore on PATH, and the server built:
# `just backup-test` sets all of that up for the dev database.

set -eu
export LC_ALL=C

here=$(cd "$(dirname "$0")" && pwd)
restore="$here/../../server/crates/backup-manager/exchequer-restore"
server="$here/../../server"
src=exchequer_backup_src
dst=exchequer_backup_dst
work=$(mktemp -d)
manager_pid=""
trap 'stop_manager; rm -rf "$work"; dropdb --if-exists $src; dropdb --if-exists $dst' EXIT

fail() {
    echo "FAIL: $*" >&2
    exit 1
}

# Starts the backup manager on $work/backups, with these settings.
start_manager() {
    env "$@" EXCHEQUER_BACKUP_DIR="$work/backups" "$manager" > "$work/manager.log" 2>&1 &
    manager_pid=$!
    for _ in $(seq 50); do
        "$manager" healthcheck 2> /dev/null && return
        sleep 0.1
    done
    fail "the manager didn't start: $(cat "$work/manager.log")"
}

stop_manager() {
    [ -z "$manager_pid" ] || { kill "$manager_pid"; wait "$manager_pid" || true; }
    manager_pid=""
}

status() {
    curl -sf "http://127.0.0.1:$EXCHEQUER_BACKUP_PORT/status"
}

# Runs exchequer-restore, expecting it to fail with a message containing $1.
refuses() {
    expected=$1
    shift
    if "$@" > "$work/out" 2>&1; then
        fail "expected a refusal ($expected): $*"
    fi
    grep -q "$expected" "$work/out" || fail "wrong message for $*: $(cat "$work/out")"
}

# Data and schema of a database, without lines that differ between dumps.
snapshot() {
    pg_dump --no-owner --no-acl --dbname="$1" | grep -v '^\\\(un\)\{0,1\}restrict '
}

(cd "$server" && cargo build -q -p backup-manager)
manager="$server/target/debug/exchequer-backup-manager"
export EXCHEQUER_BACKUP_PORT=17439
latest=$(cd "$server" && cargo run -q -p server -- schema-version)

for db in $src $dst; do
    PGOPTIONS='-c client_min_messages=warning' dropdb --if-exists "$db"
    createdb "$db"
done
(cd "$server" && cargo sqlx migrate run -D "postgres:///$src?host=$PGHOST" > /dev/null)

# Values that are easy to damage: long exact decimals, non-ASCII text, NULLs.
psql -XAq -v ON_ERROR_STOP=1 -d $src <<'SQL'
INSERT INTO commodity (id, code, kind, precision) VALUES
    ('01900000-0000-7000-8000-000000000001', 'USD', 'fiat', 2),
    ('01900000-0000-7000-8000-000000000002', 'VTSAX', 'fund', 6);
INSERT INTO party (id, name, kind) VALUES
    ('01900000-0000-7000-8000-000000000003', 'Household', 'household');
INSERT INTO account (id, name, kind, owner_id, liquid) VALUES
    ('01900000-0000-7000-8000-000000000004', 'Brokerage', 'brokerage',
     '01900000-0000-7000-8000-000000000003', false);
INSERT INTO import_batch (id, kind) VALUES
    ('01900000-0000-7000-8000-000000000006', 'manual');
INSERT INTO transaction (id, date, description, notes, import_batch_id) VALUES
    ('01900000-0000-7000-8000-000000000005', '2026-01-02', 'Café ☕ purchase', NULL,
     '01900000-0000-7000-8000-000000000006');
INSERT INTO split (transaction_id, position,
                   from_account_id, from_commodity_id, from_quantity,
                   to_account_id, to_commodity_id, to_quantity) VALUES
    ('01900000-0000-7000-8000-000000000005', 0,
     '01900000-0000-7000-8000-000000000004', '01900000-0000-7000-8000-000000000001',
     12345678901234567890.12,
     '01900000-0000-7000-8000-000000000004', '01900000-0000-7000-8000-000000000002',
     0.000001);
SQL

# Back up.
mkdir "$work/backups"
touch "$work/backups/exchequer-20260101T000000Z-v0001.dump.partial" # from a killed dump
start_manager PGDATABASE=$src
"$manager" backup > /dev/null
set -- "$work/backups"/*
[ "$#" -eq 1 ] || fail "expected one dump, found: $*"
dump=$1
[ -n "$(find "$dump" -perm 600)" ] || fail "the dump is readable by others: $(ls -l "$dump")"
name=$(basename "$dump")
expected_suffix=-v$(printf '%04d' "$latest").dump
case $name in
    exchequer-[0-9]*T[0-9]*Z"$expected_suffix") ;;
    *) fail "unexpected dump name $name" ;;
esac

status | grep -q "\"backups\":\[{\"file\":\"$name\".*\"location\":\"local\"}\]" || fail "not listed: $(status)"

# Refusals, before anything is restored.
refuses "newer than this server" env PGDATABASE=$dst "$restore" "$dump" $((latest - 1))
refuses "not found" env PGDATABASE=$dst "$restore" "$work/backups"
cp "$dump" "$work/renamed.dump"
refuses "not named like a backup" env PGDATABASE=$dst "$restore" "$work/renamed.dump"
refuses "not empty" env PGDATABASE=$src "$restore" "$dump" "$latest"
refuses "use PGPASSWORD_FILE" env PGPASSWORD=x PGDATABASE=$dst "$restore" "$dump"

# Restore, through a password file (ignored by the dev database's trust auth,
# but the file handling runs). The copy matches the original exactly.
printf 'pa:ss\\word' > "$work/password"
PGDATABASE=$dst PGPASSWORD_FILE="$work/password" "$restore" "$dump" "$latest" > /dev/null
snapshot $src > "$work/src.sql"
snapshot $dst > "$work/dst.sql"
diff -u "$work/src.sql" "$work/dst.sql" || fail "the restored database differs"
grep -q '12345678901234567890.12' "$work/dst.sql" || fail "decimal not restored"

# The server accepts the restored schema: migration checksums still match.
(cd "$server" && cargo sqlx migrate run -D "postgres:///$dst?host=$PGHOST" > /dev/null)

# A second restore over the restored data is refused.
refuses "not empty" env PGDATABASE=$dst "$restore" "$dump" "$latest"

# --replace checks the dump before dropping anything: a refusal leaves the data.
refuses "newer than this server" env PGDATABASE=$dst "$restore" --replace "$dump" $((latest - 1))
refuses "not named like a backup" env PGDATABASE=$dst "$restore" --replace "$work/renamed.dump"
[ "$(psql -XAtq -d $dst -c 'SELECT count(*) FROM split')" -eq 1 ] ||
    fail "--replace touched the database before refusing"

# --replace swaps whatever is there for the dump.
psql -XAq -v ON_ERROR_STOP=1 -d $dst -c 'DELETE FROM split'
PGDATABASE=$dst "$restore" --replace "$dump" "$latest" > /dev/null
snapshot $dst > "$work/dst.sql"
diff -u "$work/src.sql" "$work/dst.sql" || fail "the replaced database differs"

# A run that failed between drop and create can be repeated: --replace also
# works when the database is missing.
dropdb $dst
PGOPTIONS='-c client_min_messages=warning' PGDATABASE=$dst \
    "$restore" --replace "$dump" "$latest" > /dev/null
snapshot $dst > "$work/dst.sql"
diff -u "$work/src.sql" "$work/dst.sql" || fail "restore into a missing database differs"

# A backup before a migration says so, and restores too.
curl -sf -H 'Content-Type: application/json' -d '{"reason":"migration"}' \
    "http://127.0.0.1:$EXCHEQUER_BACKUP_PORT/backups" > "$work/out"
migration=$(echo "$work/backups"/*-migration.dump)
grep -q "$(basename "$migration")" "$work/out" || fail "answered $(cat "$work/out")"
PGDATABASE=$dst "$restore" --replace "$migration" "$latest" > /dev/null
stop_manager

# A failing backup says why, is remembered, and leaves nothing behind.
before=$(ls "$work/backups")
start_manager PGDATABASE=exchequer_backup_missing
refuses "does not exist" "$manager" backup
stop_manager
[ "$(ls "$work/backups")" = "$before" ] || fail "a failed backup left: $(ls "$work/backups")"
start_manager PGDATABASE=$src
status | grep -q '"last_failure":{[^}]*does not exist' || fail "forgot the failure: $(status)"
stop_manager

# The limits apply after a good backup, and leave other files alone.
touch "$work/backups/exchequer-20200101T000000Z-v0001.dump" "$work/backups/notes.txt"
start_manager PGDATABASE=$src EXCHEQUER_BACKUP_MAX_AGE_DAYS=30
[ -e "$work/backups/exchequer-20200101T000000Z-v0001.dump" ] || fail "deleted without a new backup"
"$manager" backup > /dev/null
[ ! -e "$work/backups/exchequer-20200101T000000Z-v0001.dump" ] || fail "kept a backup past its age"
stop_manager
truncate -s 2G "$work/backups/exchequer-20260101T000000Z-v0001.dump"
start_manager PGDATABASE=$src EXCHEQUER_BACKUP_MAX_SIZE_GB=1
[ ! -e "$work/backups/exchequer-20260101T000000Z-v0001.dump" ] || fail "went over the size limit"
[ -e "$dump" ] || fail "deleted a backup that fits"
[ -e "$work/backups/notes.txt" ] || fail "deleted a file that isn't a backup"
stop_manager

# The old backup container, still on its timer, is noticed; its earlier
# backups, and the manager's own, aren't mistaken for it.
start_manager PGDATABASE=$src
"$manager" backup > /dev/null
status | grep -q '"old_container":false' || fail "took its own backup for another's: $(status)"
sleep 1
cp "$dump" "$work/backups/exchequer-$(date -u +%Y%m%dT%H%M%SZ)-v$latest.dump"
status | grep -q '"old_container":true' || fail "missed the old container: $(status)"
stop_manager

echo "backup test passed"
