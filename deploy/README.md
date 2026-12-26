# Deploying Exchequer

Exchequer runs as rootless podman containers managed by systemd through
[quadlets](https://docs.podman.io/en/latest/markdown/podman-systemd.unit.5.html)
(design §14). `examples/` has a working set; copy it and keep your real units privately,
since paths and schedules are yours.

| File | What |
|---|---|
| `exchequer.network` | Private network shared by the three containers |
| `exchequer-db.volume`, `exchequer-db.container` | PostgreSQL 17, no published port |
| `exchequer-server.container` | The API, published on `127.0.0.1:7438` |
| `exchequer-backup-manager.container` | Backs up to a local drive when the server asks, copies to Azure if set up, and deletes old backups |
| `../restore` | Restores a backup |
| `../build-images` | Builds both images from a checkout, as a fallback to the released ones |

Needs podman 5 or newer (`Notify=healthy`).

## Install

Run these as the (non-root) user that will own the service, from a clone of this repo.

1. Check podman is version 5 or newer, and pick a backup directory, ideally on a separate
   drive. The examples use `/mnt/backup/exchequer`; edit
   `exchequer-backup-manager.container` if yours differs.

   ```sh
   podman --version
   mkdir -p -m 700 /mnt/backup/exchequer
   ```

2. Create the database password once. Secrets never appear in a unit file, an env file or
   this repo.

   ```sh
   openssl rand -base64 32 | tr -d '\n' | podman secret create exchequer_db_password -
   ```

   Optionally, for remote AI ([`docs/ai.md`](../docs/ai.md#remote-ai)), the Azure AI
   Foundry resource's key, pasted on stdin; then uncomment the remote AI lines in
   `exchequer-server.container`:

   ```sh
   podman secret create exchequer_remote_ai_key -
   ```

   Optionally, for prices of stocks and funds (design §3.4), a Tiingo API key; then
   uncomment the Tiingo lines:

   ```sh
   podman secret create exchequer_tiingo_api_key -
   ```

3. Pull the server and backup manager images of the newest release:

   ```sh
   podman pull ghcr.io/honkeandpastrami/exchequer-server:latest \
       ghcr.io/honkeandpastrami/exchequer-backup-manager:latest
   ```

4. Set the address people will open the web app at: in
   `deploy/examples/exchequer-server.container`, change `EXCHEQUER_ORIGIN` to your
   reverse proxy's HTTPS address (see [Reverse proxy](#reverse-proxy)). Passkeys work only
   there.

   Then install the units, where podman reads them:

   ```sh
   mkdir -p ~/.config/containers/systemd
   cp deploy/examples/exchequer.network deploy/examples/exchequer-db.volume \
      deploy/examples/*.container ~/.config/containers/systemd/
   systemctl --user daemon-reload
   systemctl --user start exchequer-server.service      # starts the others too
   loginctl enable-linger "$USER"                    # keep running after logout
   ```

   All three start at boot on their own (their `[Install]` sections). If `start` fails,
   `journalctl --user -u 'exchequer-*'` says why.

5. Check it answers:

   ```sh
   curl -s http://127.0.0.1:7438/healthz
   curl -s http://127.0.0.1:7438/version
   ```

6. Invite yourself, on the server (use your name):

   ```sh
   podman exec exchequer-server /exchequer-server invite Alex
   ```

   It prints a link that works once, for 3 hours. Open it on the phone or laptop that will
   hold your passkey, and create the passkey when the browser asks: you're signed in.

   Everything else is done signed in, in Setup → Security: invite other people, add your
   other devices, make a script's token.

   Lost every passkey? Run the same command for a new one, then delete the lost one in
   Setup → Security, which ends its sessions.

The API updates the database at startup, after a backup, and shows a page meanwhile. If that
fails, the page says so and has a *Try again* button; the data is unchanged
([Going back](../docs/deployment.md#deployment)). `GET /healthz` and `GET /version` need no
token.

Podman checks the API's health every 30 seconds (`exchequer-server healthcheck`, which asks
`/healthz`: up and reaching the database). `podman ps` shows it, and
`podman healthcheck run exchequer-server` runs it now. After three failures in a row the
container is killed and systemd restarts it; `journalctl --user -u exchequer-server` has why.

The web app is served at `/` by the same container. Through the reverse proxy, at
`EXCHEQUER_ORIGIN`, sign in with a passkey; at `http://127.0.0.1:7438/`, with a token.
Either stays in that browser until you sign out.

## Reverse proxy

TLS and access from other machines are left to a reverse proxy (design §10). The API
and the web app also work under a path, as long as the proxy strips it; with nginx:

```nginx
location /exchequer/ {
    proxy_pass http://127.0.0.1:7438/;   # the trailing / strips /exchequer
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
    proxy_set_header X-Forwarded-Proto $scheme;
}
```

Open the web app with the trailing slash (`/exchequer/`): its paths are relative to it.

## AI agents

An agent that speaks MCP connects to `EXCHEQUER_ORIGIN` followed by `/mcp`. In Claude Code:

```sh
claude mcp add --transport http exchequer https://books.example.org/exchequer/mcp
claude    # then /mcp, to sign in
```

Signing in opens the web app, which asks you to approve it; there is no token to copy.
Its tools read the ledger, and can't edit, delete or commit anything. What they return goes
to the agent's AI provider. Setup → Security lists it as a session, *Claude Code for* you, and signs it out.

- Approving one makes the server read the agent's identity document from the agent's own
  site, so the server needs outbound HTTPS.
- An agent on your computer needs to reach the server only from there. One that runs in its
  provider's cloud (Claude on the web or a phone) needs it reachable from the internet.

### MCP sign-in unreachable

If Setup → Security says so, add this next to the location above, with your path at the end
of the first line:

```nginx
location = /.well-known/oauth-authorization-server/exchequer {
    proxy_pass http://127.0.0.1:7438;    # no trailing /
}
```

## Updating

Every pull request merged to `main` is a release, published as
`ghcr.io/honkeandpastrami/exchequer-server` and `…/exchequer-backup-manager`, tagged `X.Y.Z`,
`X.Y` and `latest` ([`docs/deployment.md`](../docs/deployment.md)).

`AutoUpdate=registry` lets `podman-auto-update.timer` pull the new release and restart the
API and the backup manager on it overnight (enable it once with
`systemctl --user enable --now podman-auto-update.timer`); to update now, run
`podman auto-update`. Going back to an older release is in
[`docs/deployment.md`](../docs/deployment.md#deployment).

`deploy/build-images` builds both images from a checkout under the same names, if a
release can't be pulled; the next release replaces them.

## First-run rehearsal

Before the database holds anything real, rehearse a backup and a restore once:

1. Take a backup and look at it: `podman exec exchequer-backup-manager
   exchequer-backup-manager backup`, then `ls -l /mnt/backup/exchequer`.
2. Follow [Restore](#restore) with that file.
3. Sign in with your passkey from step 6: it works, so the data came back.

## Backups

The server asks the backup manager for one before an upgrade's migrations, after a
settlement is closed or files are imported, and once other changes have stopped for an hour.
Each is one file, `exchequer-<UTC time>-v<database version>-<release>.dump` (`pg_dump` custom
format), with the release that last ran on the database, and `-migration` before `.dump` if it
was made before migrations. Older ones have no release.

Two settings in `exchequer-backup-manager.container` limit what's kept; the newest backup
always stays:

| Setting | Default | |
|---|---|---|
| `EXCHEQUER_BACKUP_MAX_AGE_DAYS` | 365 | Older ones are deleted. Younger ones thin out: all for 7 days, one a week for 90, then one a month; those before migrations, all for 90 |
| `EXCHEQUER_BACKUP_MAX_SIZE_GB` | 10 | Over this in total, the oldest are deleted |

The web app warns on every page when backups fail; Setup → Backups says why, and so does
`journalctl --user -u exchequer-backup-manager`. To back up now:

```sh
podman exec exchequer-backup-manager exchequer-backup-manager backup
```

### Copies in Azure

Optional: until it's set up, backups stay on the local drive only. Once it is, the newest
backup is encrypted and copied to Azure after it's made, at most one a day. A failed copy is
tried again until it works, and never affects the local backup or an upgrade.

1. On your own computer, not the server, install [age](https://github.com/FiloSottile/age)
   and make a key:

   ```sh
   age-keygen -o exchequer-backup.key
   ```

   It prints the public key (`age1…`). Keep the file in your password manager: without it the
   copies can't be read, and it can't be made again.

2. In the [Azure portal](https://portal.azure.com), create a storage account (Standard), with
   blob versioning off, and in it a private container, e.g. `exchequer`.

3. In the container's *…* menu, *Access policy*, under *Immutable blob storage*, add a
   *Time-based retention* policy of 30 days, without version-level immutability. For that
   long nobody can delete or change a copy, even with the link from step 4. Leave the policy
   unlocked, so you can still remove it.

4. In the same menu, *Generate SAS*: signing method *Account key*, permissions *Create*,
   *Delete* and *List* only, and an expiry date, e.g. in 2 years. Copy the *Blob SAS URL*.

5. On the server, store the link, pasted on stdin (then Enter and Ctrl-D):

   ```sh
   podman secret create exchequer_azure_url -
   ```

6. In `~/.config/containers/systemd/exchequer-backup-manager.container`, add to
   `[Container]`, with your public key:

   ```ini
   Secret=exchequer_azure_url
   Environment=EXCHEQUER_BACKUP_AZURE_URL_FILE=/run/secrets/exchequer_azure_url
   Environment=EXCHEQUER_BACKUP_AZURE_PUBLIC_KEY=age1...
   Environment=EXCHEQUER_BACKUP_AZURE_MAX_AGE_DAYS=365
   Environment=EXCHEQUER_BACKUP_AZURE_MAX_SIZE_GB=10
   ```

7. Restart it, which copies the newest backup right away:

   ```sh
   systemctl --user daemon-reload
   systemctl --user restart exchequer-backup-manager.service
   ```

It worked if Setup → Backups shows today's *Last Azure copy*. If not, it shows the *Azure
error*. The web app warns on every page once copies have failed for 2 days, and if blob
versioning is on. Then rehearse [a restore](#restore-from-azure) once.

The two limits work like the local ones, and default to the values above. The size limit is
never passed: if every copy that could make room is still locked, nothing is uploaded until a
lock ends, and that shows as an error.

When the link expires, repeat step 4, then `podman secret rm exchequer_azure_url`, step 5 and
the restart. To stop the copies, remove the lines of step 6 and restart; those in Azure stay
until you delete them.

### Moving from the backup timer

Up to 3.7, a timer ran `exchequer-backup` every night. Updating the server doesn't touch it:
it keeps running, on its last release, and Setup → Backups says *Backup manager not set up*.
Switch by hand, once; it takes a few minutes. After a later release that changes the
database, the app can't be used until you switch; it says so.

| Old | New |
|---|---|
| `Volume=` in `exchequer-backup.container` | The same line in `exchequer-backup-manager.container`: the backups you have stay in use |
| `PG…` settings and the secret | The same; copy them only if you changed them |
| `30` in `Exec=` (backups kept) | `EXCHEQUER_BACKUP_MAX_AGE_DAYS` and `EXCHEQUER_BACKUP_MAX_SIZE_GB` ([above](#backups)) |
| `exchequer-backup.timer` | Nothing: the server decides when |

The first new backup applies the new limits to the old ones too: of those over a week old,
one a week stays. To keep them all, copy the directory first.

1. Pull the manager's image. If this fails, stop here: nothing has changed yet.

   ```sh
   podman pull ghcr.io/honkeandpastrami/exchequer-backup-manager:latest
   ```

2. Turn the timer off, and set its files aside:

   ```sh
   systemctl --user disable --now exchequer-backup.timer
   mkdir -p ~/exchequer-backup-old
   mv ~/.config/systemd/user/exchequer-backup.timer \
      ~/.config/containers/systemd/exchequer-backup.container ~/exchequer-backup-old/
   ```

3. From an up-to-date clone of this repo, copy the manager's unit, then edit it as in the
   table:

   ```sh
   cp deploy/examples/exchequer-backup-manager.container ~/.config/containers/systemd/
   ```

4. In `~/.config/containers/systemd/exchequer-server.container`, add these lines to the
   sections it has:

   ```ini
   [Unit]
   Wants=exchequer-backup-manager.service
   After=exchequer-backup-manager.service

   [Container]
   Environment=EXCHEQUER_BACKUP_MANAGER=http://exchequer-backup-manager:7439
   ```

5. Start both, and take a backup:

   ```sh
   systemctl --user daemon-reload
   systemctl --user restart exchequer-server.service    # starts the manager too
   podman exec exchequer-backup-manager exchequer-backup-manager backup
   ```

It worked if the last command prints `wrote exchequer-….dump` and Setup → Backups says
*Working*, with today's backup and your old ones on the timeline.

**Never run both.** The database is safe, but the old job deletes all but the newest 30 files,
the manager's included, and with SELinux it can lock the manager out of the directory.
Setup → Backups says *Old backup container still running* once it has run next to the
manager; do step 2, then `systemctl --user restart exchequer-backup-manager.service`.

## Restore

Restoring replaces the whole database. It's a command run by hand, never an API endpoint.

```sh
deploy/restore /mnt/backup/exchequer/exchequer-20260101T033000Z-v0034-4.0.0.dump
```

It stops the API and has the backup manager take a safety dump of the current database, so
restoring the wrong file can be undone by restoring that dump. Then it replaces the database
and starts the API again. It says which release the dump is from, and whether this server can
use it: an older one is upgraded at startup, a newer one is refused, as is a file not named like
a backup, before anything is dropped. `deploy/versions` lists which releases work with each
database version. It also refuses while anything is still connected to the database. If a
step fails, the API is left stopped; fix the problem and run it again.

If the current database is too damaged to dump, or the manager isn't running, nothing is
restored; then run `deploy/restore --no-safety-dump FILE`.

### Restore from Azure

1. In the Azure portal, open the container and download the copy you want
   (`exchequer-….dump.age`).
2. Where the key from [step 1](#copies-in-azure) is, decrypt it, keeping the rest of its name:

   ```sh
   age -d -i exchequer-backup.key -o exchequer-….dump exchequer-….dump.age
   ```

3. Copy the `.dump` file to the server, and restore it as above. On a new server,
   [install](#install) first.

The same restore runs in the test suite (`just backup-test`).
