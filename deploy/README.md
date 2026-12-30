# Running Exchequer

Exchequer runs as three rootless podman containers, managed by systemd: the server, its
database and the backup manager. You need podman 5 or newer, and a reverse proxy with HTTPS.

## Install

Run everything as the non-root user that will own the service, from a clone of this repo.

1. Create the database password, and a directory for backups, ideally on a separate drive:

   ```sh
   openssl rand -base64 32 | tr -d '\n' | podman secret create exchequer_db_password -
   mkdir -p -m 700 /mnt/backup/exchequer
   ```

2. Copy the units:

   ```sh
   mkdir -p ~/.config/containers/systemd
   cp deploy/examples/* ~/.config/containers/systemd/
   ```

3. Edit the copies:

   - `exchequer-server.container`: set `EXCHEQUER_ORIGIN` to the HTTPS address people will
     open, and `TZ` to your time zone.
   - `exchequer-backup-manager.container`: set `Volume=` to your backup directory. The limits
     on how long and how much to keep are there too.

4. Optional: for remote AI, or stock and fund prices from Tiingo,
   store the key, pasted on stdin, and uncomment its lines in `exchequer-server.container`:

   ```sh
   cat | podman secret create exchequer_remote_ai_key -     # Azure AI Foundry
   cat | podman secret create exchequer_tiingo_api_key -    # Tiingo
   ```

5. Start it, now and at every boot:

   ```sh
   podman pull ghcr.io/honkeandpastrami/exchequer-server:latest \
       ghcr.io/honkeandpastrami/exchequer-backup-manager:latest
   systemctl --user daemon-reload
   systemctl --user start exchequer-server.service    # starts the others too
   loginctl enable-linger "$USER"
   curl -s http://127.0.0.1:7438/version
   ```

6. Set up the [reverse proxy](#reverse-proxy).

7. Invite yourself, with your name:

   ```sh
   podman exec exchequer-server /exchequer-server invite Alex
   ```

   Open the link it prints, within 3 hours, on the device that will hold your passkey. Invite
   everyone else from Setup → Security.

8. Before entering anything real, press *Back up now* in Setup → Backups, [restore](#restore)
   that backup, and sign in again.

If something doesn't start, `journalctl --user -u 'exchequer-*'` says why. If you lose every
passkey, repeat step 7, then delete the lost ones in Setup → Security.

To also keep encrypted copies of the backups in Azure, see
[Backup copies in Azure](azure-copies.md).

## Reverse proxy

With nginx, to serve it under `/exchequer/`:

```nginx
location /exchequer/ {
    proxy_pass http://127.0.0.1:7438/;   # the trailing / strips /exchequer
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
    proxy_set_header X-Forwarded-Proto $scheme;
}
```

Open it with the trailing slash.

### MCP sign-in unreachable

If Setup → Security says so, add this next to the location above, with your path at the end
of the first line:

```nginx
location = /.well-known/oauth-authorization-server/exchequer {
    proxy_pass http://127.0.0.1:7438;    # no trailing /
}
```

## AI agents

Setup → Security has the address agents connect to. In Claude Code:

```sh
claude mcp add --transport http exchequer https://books.example.org/exchequer/mcp
claude    # then /mcp, to sign in
```

The server needs outbound HTTPS for the sign-in. An agent that runs in its provider's cloud,
like Claude on the web, needs the server reachable from the internet.

What an agent reads goes to its AI provider.

## Updating

To update every night:

```sh
systemctl --user enable --now podman-auto-update.timer
```

To update now, run `podman auto-update`. If a release can't be pulled, `deploy/build-images`
builds it from your clone.

### Go back a release

In `exchequer-server.container`, set `Image=` to the release, such as
`ghcr.io/honkeandpastrami/exchequer-server:9.1`, then:

```sh
systemctl --user daemon-reload
systemctl --user restart exchequer-server.service
```

If the app then says it needs a newer version, [restore](#restore) a backup made by the
release you went back to. Its name has the release.

### Backup manager not set up

If Setup → Backups says so, copy its unit and set `Volume=` to your backup directory:

```sh
cp deploy/examples/exchequer-backup-manager.container ~/.config/containers/systemd/
```

In `exchequer-server.container`, under `[Container]`, add:

```ini
Environment=EXCHEQUER_BACKUP_MANAGER=http://exchequer-backup-manager:7439
```

Then start it:

```sh
systemctl --user daemon-reload
systemctl --user start exchequer-backup-manager.service
systemctl --user restart exchequer-server.service
```

## Restore

This replaces the whole database:

```sh
deploy/restore /mnt/backup/exchequer/exchequer-20260101T033000Z-v0034-4.0.0.dump
```

It backs up the current database first, so you can undo a restore by restoring that backup.
If the current database is too damaged for that, add `--no-safety-dump` before the file.

If it fails halfway, the server stays stopped: fix the problem and run it again.

To restore from Azure, see [Backup copies in Azure](azure-copies.md#restore).
