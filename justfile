# Developer commands. `just --list` shows them all.

pg_bin := env("EXCHEQUER_PG_BIN", "/opt/homebrew/opt/postgresql@17/bin")
pgdata := justfile_directory() / "server/.pgdata"

# The dev database lives entirely in server/.pgdata/ (git-ignored): data, log
# and socket. It accepts no TCP connections and runs only between db-up and
# db-down. CI points EXCHEQUER_PGHOST at its own database instead (prefixed,
# so a PGHOST already in your shell never redirects the dev recipes).
export PGHOST := env("EXCHEQUER_PGHOST", pgdata)
export PGUSER := "exchequer"
export PGDATABASE := "exchequer"
export PSQL_HISTORY := pgdata / "psql_history"
export DATABASE_URL := "postgres://exchequer@localhost/exchequer?host=" + PGHOST

[private]
default:
    @just --list

# Start the dev database, creating it on first use.
db-up:
    #!/usr/bin/env bash
    set -euo pipefail
    if [ ! -d "{{pgdata}}/data" ]; then
        mkdir -p "{{pgdata}}" && chmod 700 "{{pgdata}}"
        "{{pg_bin}}/initdb" -D "{{pgdata}}/data" -U exchequer --auth=trust \
            -E UTF8 --locale=en_US.UTF-8 > "{{pgdata}}/initdb.log"
    fi
    "{{pg_bin}}/pg_ctl" -D "{{pgdata}}/data" -l "{{pgdata}}/postgres.log" -w \
        -o "-c listen_addresses='' -c unix_socket_directories='{{pgdata}}'" start
    "{{pg_bin}}/psql" -d postgres -tAc "SELECT 1 FROM pg_database WHERE datname = 'exchequer'" \
        | grep -q 1 || "{{pg_bin}}/createdb" exchequer
    # For tools that read .env (sqlx macros, editors).
    echo "DATABASE_URL=$DATABASE_URL" > "{{justfile_directory()}}/server/.env"
    # The sqlx macros check queries against this schema at compile time.
    cd "{{justfile_directory()}}/server" && cargo sqlx migrate run

# Stop the dev database.
db-down:
    "{{pg_bin}}/pg_ctl" -D "{{pgdata}}/data" -m fast stop

# Delete the dev database entirely and start a fresh one.
db-reset:
    -"{{pg_bin}}/pg_ctl" -D "{{pgdata}}/data" -m fast stop
    rm -rf "{{pgdata}}"
    just db-up

# Open psql on the dev database.
psql:
    "{{pg_bin}}/psql"

# Format, lint and test everything (the dev database must be up).
check: sweep
    cd server && cargo fmt --check
    cd server && cargo sqlx prepare --workspace --check -- --all-targets
    cd server && cargo clippy --all-targets -- -D warnings
    cd server && cargo deny check licenses bans sources
    shellcheck deploy/build-images deploy/restore deploy/tests/backup.sh deploy/tests/image-smoke.sh deploy/version deploy/release-version deploy/versions deploy/tests/release-version.sh deploy/tests/versions.sh
    cd server && cargo test
    just backup-test
    deploy/tests/release-version.sh
    deploy/tests/versions.sh

# Trim server/target: incremental data untouched for 3 days (rustc never
# removes it), then cap the rest at 20GB if cargo-sweep is installed.
sweep:
    #!/usr/bin/env bash
    set -euo pipefail
    server="{{justfile_directory()}}/server"
    # Only ever cargo's own cache directory.
    [ -f "$server/target/CACHEDIR.TAG" ] || exit 0
    if [ -d "$server/target/debug/incremental" ]; then
        find "$server/target/debug/incremental" -mindepth 1 -maxdepth 1 \
            -type d -name '*-*' -mtime +3 -exec rm -rf {} +
    fi
    if command -v cargo-sweep > /dev/null; then
        cargo sweep --maxsize 20GB "$server" > /dev/null
    fi

# Back up a scratch database with the backup manager and restore it into
# another, also through deploy/restore (the dev database must be up).
backup-test:
    PATH="{{pg_bin}}:$PATH" deploy/tests/backup.sh

# Regenerate the committed OpenAPI document.
spec:
    cd server && cargo run -q -p server -- openapi > ../api/openapi.json.tmp
    mv api/openapi.json.tmp api/openapi.json
    cd server && cargo run -q -p server -- mcp > ../api/mcp.json.tmp
    mv api/mcp.json.tmp api/mcp.json

# Regenerate the committed query cache (server/.sqlx), so builds work
# without a database. Run after changing any query or migration.
prepare:
    cd server && cargo sqlx prepare --workspace -- --all-targets

# Run the server against the dev database (just db-up first).
serve:
    cd server && DB_HOST="{{pgdata}}" DB_USER=exchequer DB_NAME=exchequer cargo run -p server

# The web app: format, lint, types, tests, licences, the generated API types
# matching api/openapi.json, and a production build.
web-check:
    cd web && npm ci --no-audit --no-fund --loglevel=error
    cd web && npm run lint
    cd web && npm run check
    cd web && npm test
    # No GPL dependencies (design §16.4).
    cd web && npx --yes license-checker-rseidelsohn@5.0.1 --excludePrivatePackages --summary --failOn 'GPL-2.0;GPL-3.0;AGPL-3.0;LGPL-2.1;LGPL-3.0;GPL-2.0-only;GPL-3.0-only;GPL-2.0-or-later;GPL-3.0-or-later;AGPL-3.0-only;AGPL-3.0-or-later;LGPL-2.1-only;LGPL-3.0-only;LGPL-2.1-or-later;LGPL-3.0-or-later' > /dev/null
    cd web && npm run build
    cd web && npm run gen > /dev/null
    git diff --exit-code -- web/src/lib/api

# Every doc is within its word limit (docs/limits).
docs-check:
    #!/usr/bin/env bash
    set -euo pipefail
    bad=0
    while read -r doc; do
        # Not wc: what it counts as a word depends on the locale.
        words=$(awk '{ n += NF } END { print n + 0 }' "$doc")
        limit=$(awk -v d="$doc" '$2 == d { print $1 }' docs/limits)
        if [ -z "$limit" ]; then
            echo "$doc has no limit in docs/limits"
            bad=1
        elif [ "$words" -gt "$limit" ]; then
            echo "$doc has $words words, over its limit of $limit: cut something, don't raise it"
            bad=1
        fi
    done < <(git ls-files '*.md')
    exit $bad

# This checkout's version, from git tags: what a build would report.
version:
    @deploy/version
