//! The keys to the backups in the cloud. Each passkey has one of its own: the
//! browser gets a secret from the passkey (WebAuthn's PRF extension), always
//! the same, and a key pair follows from it. Backups are encrypted to the
//! public halves; the secret isn't kept anywhere, so opening one takes a
//! passkey.

use age::pq::{Identity, Recipient};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use bech32::{Bech32, Hrp};

/// The key pair of a passkey's secret: 32 bytes as base64url. `None` if it
/// isn't that.
#[must_use]
pub fn identity(secret: &str) -> Option<Identity> {
    let secret: [u8; 32] = BASE64_URL_SAFE_NO_PAD
        .decode(secret)
        .ok()?
        .try_into()
        .ok()?;
    // How `age` reads one.
    let prefix = Hrp::parse("age-secret-key-pq-").ok()?;
    bech32::encode::<Bech32>(prefix, &secret)
        .ok()?
        .to_uppercase()
        .parse()
        .ok()
}

/// The public half, to encrypt to.
#[must_use]
pub fn public(secret: &str) -> Option<String> {
    identity(secret).map(|i| i.to_public().to_string())
}

/// Reads what [`public`] returned.
#[must_use]
pub fn recipient(public: &str) -> Option<Recipient> {
    public.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_always_gives_the_same_key() {
        let secret = BASE64_URL_SAFE_NO_PAD.encode([7; 32]);
        let key = public(&secret).unwrap();
        assert_eq!(public(&secret).unwrap(), key);
        assert!(recipient(&key).is_some());
        assert_ne!(
            public(&BASE64_URL_SAFE_NO_PAD.encode([8; 32])).unwrap(),
            key
        );
        for bad in ["", "AAAA", "not base64!"] {
            assert!(public(bad).is_none(), "{bad}");
        }
    }
}
