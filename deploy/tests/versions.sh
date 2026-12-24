#!/usr/bin/env bash
# deploy/versions on a scratch repository.

set -euo pipefail

here=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

mkdir -p "$work/deploy" "$work/server/migrations"
cp "$here/deploy/versions" "$work/deploy/"
cd "$work"
git init -q -b main
git config user.name test && git config user.email test@example.com
release() { # version, and a migration it adds
    [ -z "${2:-}" ] || touch "server/migrations/$2.sql"
    git add -A && git commit -q --allow-empty -m "$1"
    git tag -a "v$1" -m "v$1"
}

release 0.1.0                  # before there was a database
release 0.9.0 0008_first
release 0.10.0                 # after 0.9.0, though not alphabetically
release 1.0.0 0009_second
touch server/migrations/0010_unreleased.sql
git add -A && git commit -q -m unreleased
git tag -a other -m other
want='9 1.0.0 1.0.0
8 0.9.0 0.10.0'
got=$(deploy/versions)
[ "$got" = "$want" ] || { echo "expected:"; echo "$want"; echo "got:"; echo "$got"; exit 1; }
