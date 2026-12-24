#!/bin/sh
# image-smoke.sh: start a built server image against a database on localhost
# and check it answers; have the backup manager's image back that database up.
#
#   deploy/tests/image-smoke.sh SERVER_IMAGE BACKUP_MANAGER_IMAGE [VERSION]
#
# With VERSION, /version must report it. Uses docker unless CONTAINER is set
# (e.g. CONTAINER=podman). CI runs it against a Postgres service.

set -eu

server=$1
backup=$2
version=${3:-}
run=${CONTAINER:-docker}

$run run --rm "$server" schema-version
$run run --rm "$server" release
$run run -d --name exchequer-smoke --network host \
    -e DB_HOST=localhost -e DB_USER=exchequer -e DB_NAME=exchequer \
    -e EXCHEQUER_BIND=127.0.0.1:7438 "$server" > /dev/null
dumps=$(mktemp -d)
trap '$run logs exchequer-smoke; $run logs exchequer-smoke-backups; $run rm -f exchequer-smoke exchequer-smoke-backups > /dev/null' EXIT

for _ in $(seq 30); do
    # It answers while it sets the database up, too.
    curl -sf http://127.0.0.1:7438/healthz | grep -q '"status":"ok"' && break
    sleep 1
done
reported=$(curl -sf http://127.0.0.1:7438/version)
echo "$reported"
if [ -n "$version" ]; then
    echo "$reported" | grep -q "\"version\":\"$version\"" || {
        echo "expected version $version" >&2
        exit 1
    }
fi
# The web app is served at / (design §13).
curl -sf http://127.0.0.1:7438/ | grep -q '_app/immutable'
test "$($run inspect -f '{{.State.Running}}' exchequer-smoke)" = true
# The container's health check (the image has no shell or curl).
$run exec exchequer-smoke /exchequer-server healthcheck
# The backup manager: it answers its health check, and makes a backup.
$run run -d --name exchequer-smoke-backups --network host \
    -e PGHOST=localhost -e PGUSER=exchequer -e PGDATABASE=exchequer \
    -v "$dumps:/backups" "$backup" > /dev/null
for _ in $(seq 30); do
    $run exec exchequer-smoke-backups exchequer-backup-manager healthcheck 2> /dev/null && break
    sleep 1
done
$run exec exchequer-smoke-backups exchequer-backup-manager backup
ls "$dumps"/exchequer-*.dump
# And restores it, with the image's own Postgres tools.
$run exec -e PGDATABASE=exchequer_smoke_restored exchequer-smoke-backups sh -c \
    'exchequer-backup-manager restore --replace /backups/exchequer-*.dump && dropdb exchequer_smoke_restored'
# It stops when told to, not when killed.
$run stop -t 10 exchequer-smoke-backups > /dev/null
test "$($run inspect -f '{{.State.ExitCode}}' exchequer-smoke-backups)" = 0
