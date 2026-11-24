use super::{
    FetchVerifiedNodeShasumsError,
    node_release_keys::NODE_RELEASE_KEYS,
};
use derive_more::{
    Display,
    Error,
};
use pgp::{
    composed::{
        CleartextSignedMessage,
        Deserializable,
        DetachedSignature,
        SignedPublicKey,
    },
    packet::Signature,
    types::KeyDetails,
};
use std::{
    io::Cursor,
    sync::Arc,
};

/// An `OpenPGP` public key pnpm embeds to verify a release it downloads,
/// together with the fingerprint the embedded copy must have.
pub struct TrustedReleaseKey {
    pub fingerprint: &'static str,
    pub armored_key: &'static str,
}

/// Why a detached release signature could not be checked.
#[derive(Debug, Display, Error)]
pub enum ReleaseSignatureError {
    Unreadable {
        #[error(source)]
        error: Arc<pgp::errors::Error>,
    },

    #[display("embedded release key fingerprint mismatch: expected {expected}, got {actual}")]
    FingerprintMismatch {
        #[error(not(source))]
        expected: &'static str,
        #[error(not(source))]
        actual: String,
    },
}

/// Whether `signature_bytes`, a detached signature in binary or ASCII-armored
/// form, is a signature of `content` made by one of `keys` or one of their
/// subkeys.
pub fn is_signed_by_trusted_key(
    content: &[u8],
    signature_bytes: &[u8],
    keys: &[TrustedReleaseKey],
) -> Result<bool, ReleaseSignatureError> {
    let signature = if signature_bytes.starts_with(b"-----BEGIN PGP SIGNATURE-----") {
        DetachedSignature::from_armor_single(Cursor::new(signature_bytes))
            .map(|(signature, _headers)| signature)
    } else {
        DetachedSignature::from_bytes(Cursor::new(signature_bytes))
    }
    .map_err(signature_unreadable)?;
    is_any_signed_by_trusted_key(std::slice::from_ref(&signature.signature), content, keys)
}

/// The text of `message`, an ASCII-armored cleartext-signed message, if one
/// of its signatures was made by one of `keys` or one of their subkeys.
///
/// The text is the signed form, with `\r\n` line endings.
pub(crate) fn cleartext_signed_by_trusted_key(
    message: &str,
    keys: &[TrustedReleaseKey],
) -> Result<Option<String>, ReleaseSignatureError> {
    let (message, _headers) =
        CleartextSignedMessage::from_string(message).map_err(signature_unreadable)?;
    let text = message.signed_text();
    let signed = is_any_signed_by_trusted_key(message.signatures(), text.as_bytes(), keys)?;
    Ok(signed.then_some(text))
}

fn is_any_signed_by_trusted_key(
    signatures: &[Signature],
    content: &[u8],
    keys: &[TrustedReleaseKey],
) -> Result<bool, ReleaseSignatureError> {
    for key in keys {
        let key = read_trusted_key(key)?;
        let made_by_key = |signature: &Signature| {
            signature.verify(&key.primary_key, content).is_ok()
                || key.public_subkeys
                    .iter()
                    .any(|subkey| signature.verify(subkey, content).is_ok())
        };
        if signatures.iter().any(made_by_key) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn is_signed_by_trusted_node_release_key(
    content: &[u8],
    signature_bytes: &[u8],
) -> Result<bool, FetchVerifiedNodeShasumsError> {
    is_signed_by_trusted_key(content, signature_bytes, NODE_RELEASE_KEYS)
        .map_err(|error| match error {
            ReleaseSignatureError::Unreadable { error } => {
                FetchVerifiedNodeShasumsError::SignatureUnreadable { error }
            }
            ReleaseSignatureError::FingerprintMismatch { expected, actual } => {
                FetchVerifiedNodeShasumsError::EmbeddedKeyFingerprintMismatch { expected, actual }
            }
        })
}

fn read_trusted_key(
    trusted_key: &TrustedReleaseKey,
) -> Result<SignedPublicKey, ReleaseSignatureError> {
    let (key, _headers) = SignedPublicKey::from_armor_single(trusted_key.armored_key.as_bytes())
        .map_err(signature_unreadable)?;
    let actual_fingerprint = key.fingerprint().to_string();
    let fingerprint_matches = actual_fingerprint.eq_ignore_ascii_case(trusted_key.fingerprint);
    if !fingerprint_matches {
        return Err(ReleaseSignatureError::FingerprintMismatch {
            expected: trusted_key.fingerprint,
            actual: actual_fingerprint,
        });
    }
    Ok(key)
}

fn signature_unreadable(error: pgp::errors::Error) -> ReleaseSignatureError {
    ReleaseSignatureError::Unreadable { error: Arc::new(error) }
}
