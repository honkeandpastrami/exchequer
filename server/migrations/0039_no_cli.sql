-- The CLI is gone (design §2), and with it the sign-in only it used. Its
-- tokens work until they expire or are revoked.
SELECT migration_drops('device_sign_in');
DROP TABLE device_sign_in;
