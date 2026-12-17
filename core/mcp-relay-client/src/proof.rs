//! Opening the Worker's device challenge (`POST /v1/mcp-relay/challenge`).
//!
//! The relay routes need proof that the caller holds this device's private key, not only its public key. The
//! device key is X25519 (an encryption key), so the Worker seals a 32-byte value to the device's public key and the
//! client sends it back opened, as `proof: { value, expUnix }`. The format is the Worker's
//! (`server/src/mcpRelay.ts`, "Device proof"):
//!
//! ```text
//! base64url_nopad( 0x01 || epk[32] || iv[12] || AES-256-GCM(key, iv, value[32], aad) )
//! shared = X25519(device secret, epk), refused if all zero
//! key    = HKDF-SHA256(ikm = shared, salt = epk || device public key, info = "whimbrel-mcp-relay-challenge/v1")
//! aad    = "whimbrel-mcp-relay-challenge/v1:" + exp_unix in decimal
//! ```
//!
//! `tests/fixtures/relay-challenge-vector.json` was sealed by the Worker's code and is checked by both sides.

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use hkdf::Hkdf;
use sha2::Sha256;
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::Zeroizing;

const VERSION: u8 = 1;
const INFO: &str = "whimbrel-mcp-relay-challenge/v1";
/// version, ephemeral public key, IV, then the 32-byte value and the 16-byte tag.
const SEALED_LEN: usize = 1 + 32 + 12 + 32 + 16;

/// This device's X25519 key, from the base64 secret the app keeps. No `Debug`: it is the private key.
#[derive(Clone)]
pub(crate) struct DeviceSecret {
    secret: StaticSecret,
    public: [u8; 32],
}

impl DeviceSecret {
    /// The standard-base64 32-byte secret, as `whimbrel_sync_generate_device_keypair` gives it. None when it is not
    /// that.
    pub(crate) fn from_base64(secret_b64: &str) -> Option<DeviceSecret> {
        let bytes = Zeroizing::new(STANDARD.decode(secret_b64.trim().as_bytes()).ok()?);
        let arr: [u8; 32] = bytes.as_slice().try_into().ok()?;
        let secret = StaticSecret::from(arr);
        let public = PublicKey::from(&secret).to_bytes();
        Some(DeviceSecret { secret, public })
    }

    /// The public key, standard base64, as the Worker's devices table holds it.
    pub(crate) fn public_key_base64(&self) -> String {
        STANDARD.encode(self.public)
    }

    /// Opens a sealed challenge for `exp_unix` and returns the proof value, base64url without padding (the form the
    /// Worker checks). None for anything that does not open: a wrong key, a changed byte or expiry, a bad length.
    pub(crate) fn open(&self, sealed_b64url: &str, exp_unix: u64) -> Option<Zeroizing<String>> {
        let raw = URL_SAFE_NO_PAD.decode(sealed_b64url.as_bytes()).ok()?;
        if raw.len() != SEALED_LEN || raw[0] != VERSION {
            return None;
        }
        let epk: [u8; 32] = raw[1..33].try_into().ok()?;
        let iv = &raw[33..45];
        let ct = &raw[45..];
        let shared = self.secret.diffie_hellman(&PublicKey::from(epk));
        if !shared.was_contributory() {
            return None;
        }
        let mut salt = [0u8; 64];
        salt[..32].copy_from_slice(&epk);
        salt[32..].copy_from_slice(&self.public);
        let mut key = Zeroizing::new([0u8; 32]);
        Hkdf::<Sha256>::new(Some(&salt), shared.as_bytes()).expand(INFO.as_bytes(), &mut *key).ok()?;
        let aad = format!("{INFO}:{exp_unix}");
        let cipher = Aes256Gcm::new_from_slice(&*key).ok()?;
        let value = Zeroizing::new(cipher.decrypt(Nonce::from_slice(iv), Payload { msg: ct, aad: aad.as_bytes() }).ok()?);
        if value.len() != 32 {
            return None;
        }
        Some(Zeroizing::new(URL_SAFE_NO_PAD.encode(&*value)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Worker's own output for fixed inputs (server/test/mcpRelay.realsql.test.ts re-seals it byte for byte).
    const VECTOR: &str = include_str!("../tests/fixtures/relay-challenge-vector.json");

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    fn vector() -> (DeviceSecret, serde_json::Value) {
        let v: serde_json::Value = serde_json::from_str(VECTOR).unwrap();
        let secret = DeviceSecret::from_base64(&STANDARD.encode(hex(v["device_secret_hex"].as_str().unwrap()))).unwrap();
        (secret, v)
    }

    #[test]
    fn opens_the_shared_server_vector() {
        let (secret, v) = vector();
        assert_eq!(secret.public.to_vec(), hex(v["device_public_hex"].as_str().unwrap()));
        let value = secret.open(v["sealed"].as_str().unwrap(), v["exp_unix"].as_u64().unwrap()).expect("opens");
        assert_eq!(URL_SAFE_NO_PAD.decode(value.as_bytes()).unwrap(), hex(v["plaintext_hex"].as_str().unwrap()));
        assert_eq!(value.len(), 43);
    }

    #[test]
    fn a_wrong_key_a_changed_byte_or_another_expiry_does_not_open() {
        let (secret, v) = vector();
        let sealed = v["sealed"].as_str().unwrap();
        let exp = v["exp_unix"].as_u64().unwrap();
        // Another device's key.
        let other = DeviceSecret::from_base64(&STANDARD.encode([7u8; 32])).unwrap();
        assert!(other.open(sealed, exp).is_none());
        // The expiry is bound in.
        assert!(secret.open(sealed, exp + 1).is_none());
        // Every single-byte change (version, ephemeral key, IV, ciphertext, tag).
        let raw = URL_SAFE_NO_PAD.decode(sealed).unwrap();
        for i in 0..raw.len() {
            let mut bad = raw.clone();
            bad[i] ^= 1;
            assert!(secret.open(&URL_SAFE_NO_PAD.encode(&bad), exp).is_none(), "byte {i}");
        }
        // Short, long, not base64url.
        assert!(secret.open(&URL_SAFE_NO_PAD.encode(&raw[..raw.len() - 1]), exp).is_none());
        assert!(secret.open(&format!("{sealed}AA"), exp).is_none());
        assert!(secret.open("!!!", exp).is_none());
    }

    #[test]
    fn a_low_order_ephemeral_key_is_refused() {
        let (secret, v) = vector();
        let mut raw = URL_SAFE_NO_PAD.decode(v["sealed"].as_str().unwrap()).unwrap();
        raw[1..33].copy_from_slice(&[0u8; 32]);
        assert!(secret.open(&URL_SAFE_NO_PAD.encode(&raw), v["exp_unix"].as_u64().unwrap()).is_none());
    }

    #[test]
    fn the_secret_must_be_32_bytes_of_standard_base64() {
        assert!(DeviceSecret::from_base64("").is_none());
        assert!(DeviceSecret::from_base64(&STANDARD.encode([1u8; 31])).is_none());
        assert!(DeviceSecret::from_base64(&STANDARD.encode([1u8; 33])).is_none());
        assert!(DeviceSecret::from_base64("not base64!").is_none());
        let s = DeviceSecret::from_base64(&STANDARD.encode([1u8; 32])).unwrap();
        assert_eq!(s.public_key_base64().len(), 44);
    }
}
