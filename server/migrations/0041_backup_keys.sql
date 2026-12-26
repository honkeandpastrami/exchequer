-- The key that only this passkey can unlock, once it has signed in: copies of
-- the backups in the cloud are encrypted to every passkey's. An age public
-- key, not a secret.
ALTER TABLE passkey ADD COLUMN backup_key text;
