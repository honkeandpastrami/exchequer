# Backup copies in Azure

Optional: the backup manager can keep encrypted copies of the backups in Azure, which survive
the loss of the server and its backup drive. Only your household's passkeys can open them.

## Set up

1. In the [Azure portal](https://portal.azure.com), create a storage account (Standard), and
   in it a private container, e.g. `exchequer`.

2. In the storage account, open *Containers*. In the container's *…* menu, press *Generate
   SAS*, and fill in:

   - *Signing method*: *Account key*
   - *Permissions*: tick *Read*, *Create*, *Delete* and *List*, and nothing else
   - *Expiry*: the day the link stops working. The default is soon, so change it.

   Leave the other fields as they are. Press *Generate SAS token and URL*, and copy the *Blob
   SAS URL*. Azure shows it only once.

3. On the server, store the link. Run this, paste the link, then press Enter and Ctrl-D:

   ```sh
   cat | podman secret create exchequer_azure_url -
   ```

4. In `~/.config/containers/systemd/exchequer-backup-manager.container`, under `[Container]`,
   add:

   ```ini
   Secret=exchequer_azure_url
   Environment=EXCHEQUER_BACKUP_AZURE_URL_FILE=/run/secrets/exchequer_azure_url
   ```

5. Restart it:

   ```sh
   systemctl --user daemon-reload
   systemctl --user restart exchequer-backup-manager.service
   ```

6. Open Setup → Backups. If it asks for a passkey, press *Use passkey*. It works once a copy
   shows in *Stored in Azure*.

## Restore

List the backups in Azure, then restore one. This replaces the whole database:

```sh
deploy/restore --azure
deploy/restore --azure exchequer-20260101T033000Z-v0034-4.0.0.dump
```

The second command prints a link. Open it, and use a passkey that signed in before the backup
was made.

On a new server, first do steps 1 to 6 of [Install](README.md#install), at the same web
address as before: passkeys work only there. Then do steps 2 to 5 above.

## Renew the link

Setup → Backups says so 14 days before the link expires. Make a new one as in step 2, then
replace the secret:

```sh
podman secret rm exchequer_azure_url
cat | podman secret create exchequer_azure_url -
systemctl --user restart exchequer-backup-manager.service
```

## Turn it off

Remove the lines of step 4 and restart as in step 5. The copies in Azure stay until you delete
them.
