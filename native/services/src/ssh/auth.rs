use russh::keys::decode_secret_key;
use russh::{
    client,
    keys::{HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate},
};
use std::sync::Arc;

/// Only the service layer can defer trust decisions to its known-hosts store.
pub(crate) fn check_fingerprint(
    host_key: &PublicKeyOrCertificate,
    expected: Option<&str>,
) -> Option<(String, bool)> {
    // Stored pins cover plain host keys only. We have no host CA trust policy.
    let PublicKeyOrCertificate::PublicKey { key, .. } = host_key else {
        return None;
    };
    let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
    let accepted = expected.is_none_or(|value| value == fingerprint);
    Some((fingerprint, accepted))
}

/// Decode an OpenSSH/PEM private key. An empty passphrase means none.
pub(crate) fn decode_private_key(
    key: &str,
    passphrase: Option<&str>,
) -> Result<russh::keys::PrivateKey, String> {
    decode_secret_key(key, passphrase.filter(|value| !value.is_empty()))
        .map_err(|error| format!("Private key parse error: {error}"))
}

/// Offer one already-decoded key. The server's verdict comes back as-is so the
/// caller decides what a rejection means.
pub(crate) async fn authenticate_with_decoded_key<H: client::Handler>(
    session: &mut client::Handle<H>,
    user: String,
    key: Arc<russh::keys::PrivateKey>,
) -> Result<client::AuthResult, String> {
    let rsa_hash = session
        .best_supported_rsa_hash()
        .await
        .map_err(|error| format!("Failed to determine RSA hash algorithm: {error}"))?
        .flatten();
    session
        .authenticate_publickey(user, PrivateKeyWithHashAlg::new(key, rsa_hash))
        .await
        .map_err(|error| format!("Private key auth error: {error}"))
}
