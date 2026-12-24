//! Minisign legacy Ed25519 signature verification (`#![no_std]` + `alloc`).
//!
//! Matches `web/public/js/bud/manifest.js` and `web/public/js/bud/keys.js` 1:1.
//! Prehashed (`ED`) signatures are explicitly refused with [`BudErrorCode::Prehashed`]
//! so both native hosts and WebCrypto verify the exact same legacy (`Ed`) signatures.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use ed25519_dalek::{Signature as Ed25519Signature, VerifyingKey};

use crate::error::{BudError, BudErrorCode};

/// Release signing public keys trusted by `plisp-bud`, matching `web/public/js/bud/keys.js`
/// and `tools/firmware-release.pub` (CADR-0298 item 3, CADR-0309 item 5).
///
/// Key `RWRRxUTre0LmCM/6CcyzyBatWECQvK+tU9J/pQfkt73JoiKMT1sK4XWC` has minisign key ID
/// `08E6427BEB44C551` (file-order hex `51c544eb7b42e608`).
pub const RELEASE_KEYS: &[&str] = &[
    // 2026-12-06, minisign key id 08E6427BEB44C551; the secret is kept offline (WS-INT-15).
    "RWRRxUTre0LmCM/6CcyzyBatWECQvK+tU9J/pQfkt73JoiKMT1sK4XWC",
];

/// Parse and return the built-in trusted [`RELEASE_KEYS`].
pub fn release_keys() -> Vec<PublicKey> {
    RELEASE_KEYS
        .iter()
        .map(|k| parse_public_key(k).expect("built-in RELEASE_KEYS entry must be valid"))
        .collect()
}

/// Lowercase hexadecimal encoding of `bytes`.
pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// A parsed minisign Ed25519 public key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicKey {
    /// 8-byte key ID in file order (matches JS `parsePublicKey().id` when hex-encoded).
    pub id: [u8; 8],
    /// Raw 32-byte Ed25519 public key bytes.
    pub pk: [u8; 32],
}

impl PublicKey {
    /// Lowercase hex key ID in file order (matches JS `parsePublicKey().id`,
    /// e.g. `"51c544eb7b42e608"` for the release key).
    pub fn id_hex(&self) -> String {
        hex_encode(&self.id)
    }

    /// Uppercase hex key ID in minisign display order (reversed bytes,
    /// e.g. `"08E6427BEB44C551"` for the release key).
    pub fn minisign_id_hex(&self) -> String {
        let mut rev = self.id;
        rev.reverse();
        hex_encode(&rev).to_ascii_uppercase()
    }
}

/// Minisign signature algorithm tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureAlg {
    /// Legacy non-prehashed Ed25519 (`b"Ed"`), accepted by both `plisp-bud` and WebCrypto.
    Legacy,
    /// Prehashed BLAKE2b-512 Ed25519 (`b"ED"`), rejected with [`BudErrorCode::Prehashed`].
    Prehashed,
}

/// A parsed minisign `.sig` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub alg: SignatureAlg,
    pub id: [u8; 8],
    pub sig: [u8; 64],
    pub trusted_comment: String,
    pub global_sig: [u8; 64],
}

/// Parse a minisign public key from either a `.pub` file or its bare base64 line.
pub fn parse_public_key(text: &str) -> Result<PublicKey, BudError> {
    let line = text
        .split('\n')
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("untrusted comment:"))
        .next_back()
        .unwrap_or("");
    let raw = B64
        .decode(line)
        .map_err(|_| BudError::new(BudErrorCode::BadKey, "not base64"))?;
    if raw.len() != 42 || raw[0] != b'E' || raw[1] != b'd' {
        return Err(BudError::new(
            BudErrorCode::BadKey,
            "not a minisign Ed25519 key",
        ));
    }
    let mut id = [0u8; 8];
    let mut pk = [0u8; 32];
    id.copy_from_slice(&raw[2..10]);
    pk.copy_from_slice(&raw[10..42]);
    // Validate the Ed25519 public key point early so corrupt keys report `bad-key`.
    VerifyingKey::from_bytes(&pk)
        .map_err(|_| BudError::new(BudErrorCode::BadKey, "invalid Ed25519 public key"))?;
    Ok(PublicKey { id, pk })
}

/// Parse a 4-line minisign signature file.
pub fn parse_signature(text: &str) -> Result<Signature, BudError> {
    let lines: Vec<&str> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    if lines.len() < 4
        || !lines[0].starts_with("untrusted comment:")
        || !lines[2].starts_with("trusted comment: ")
    {
        return Err(BudError::new(
            BudErrorCode::BadSignature,
            "not a minisign signature file",
        ));
    }
    let raw = B64
        .decode(lines[1].trim())
        .map_err(|_| BudError::new(BudErrorCode::BadSignature, "not base64"))?;
    let global = B64
        .decode(lines[3].trim())
        .map_err(|_| BudError::new(BudErrorCode::BadSignature, "not base64"))?;
    if raw.len() != 74 || global.len() != 64 {
        return Err(BudError::new(BudErrorCode::BadSignature, "wrong length"));
    }
    let alg = match &raw[0..2] {
        b"Ed" => SignatureAlg::Legacy,
        b"ED" => SignatureAlg::Prehashed,
        other => {
            return Err(BudError::new(
                BudErrorCode::BadSignature,
                format!("unknown algorithm {:02x}{:02x}", other[0], other[1]),
            ));
        }
    };
    let mut id = [0u8; 8];
    let mut sig = [0u8; 64];
    let mut global_sig = [0u8; 64];
    id.copy_from_slice(&raw[2..10]);
    sig.copy_from_slice(&raw[10..74]);
    global_sig.copy_from_slice(&global[0..64]);
    let trusted_comment = String::from(&lines[2]["trusted comment: ".len()..]);
    Ok(Signature {
        alg,
        id,
        sig,
        trusted_comment,
        global_sig,
    })
}

/// Verify `bytes` against a minisign legacy (`Ed`) signature using one of `keys`.
///
/// Returns the verified trusted comment on success. Rejects prehashed (`ED`) signatures with
/// [`BudErrorCode::Prehashed`], unrecognized key IDs with [`BudErrorCode::UnknownKey`], and
/// invalid message or global signatures with [`BudErrorCode::BadSignature`].
pub fn verify_signed(bytes: &[u8], sig_text: &str, keys: &[PublicKey]) -> Result<String, BudError> {
    let s = parse_signature(sig_text)?;
    if s.alg == SignatureAlg::Prehashed {
        return Err(BudError::new(
            BudErrorCode::Prehashed,
            "sign with minisign -l",
        ));
    }
    let key = keys
        .iter()
        .find(|k| k.id == s.id)
        .ok_or_else(|| BudError::new(BudErrorCode::UnknownKey, hex_encode(&s.id)))?;

    let vk = VerifyingKey::from_bytes(&key.pk)
        .map_err(|_| BudError::new(BudErrorCode::BadKey, "invalid Ed25519 public key"))?;

    let msg_sig = Ed25519Signature::from_bytes(&s.sig);
    vk.verify_strict(bytes, &msg_sig)
        .map_err(|_| BudError::from_code(BudErrorCode::BadSignature))?;

    let mut global_msg = Vec::with_capacity(64 + s.trusted_comment.len());
    global_msg.extend_from_slice(&s.sig);
    global_msg.extend_from_slice(s.trusted_comment.as_bytes());
    let global_sig = Ed25519Signature::from_bytes(&s.global_sig);
    vk.verify_strict(&global_msg, &global_sig)
        .map_err(|_| BudError::new(BudErrorCode::BadSignature, "trusted comment"))?;

    Ok(s.trusted_comment)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_key_parses_with_expected_id() {
        let keys = release_keys();
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].id_hex(), "51c544eb7b42e608");
        assert_eq!(keys[0].minisign_id_hex(), "08E6427BEB44C551");
    }

    #[test]
    fn bad_public_key_rejected() {
        let err = parse_public_key("untrusted comment: x\n!!!not base64").unwrap_err();
        assert_eq!(err.code, BudErrorCode::BadKey);
    }
}
