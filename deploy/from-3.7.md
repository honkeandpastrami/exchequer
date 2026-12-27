# Moving from the backup timer

Up to 3.7, a timer ran `exchequer-backup` every night. Updating the server doesn't touch it:
it keeps running, on its last release, and Setup → Backups says *Backup manager not set up*.
Switch by hand, once; it takes a few minutes. After a later release that changes the
database, the app can't be used until you switch; it says so.

| Old | New |
|---|---|
| `Volume=` in `exchequer-backup.container` | The same line in `exchequer-backup-manager.container`: the backups you have stay in use |
| `PG…` settings and the secret | The same; copy them only if you changed them |
| `30` in `Exec=` (backups kept) | `EXCHEQUER_BACKUP_MAX_AGE_DAYS` and `EXCHEQUER_BACKUP_MAX_SIZE_GB` (in the unit) |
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
