//! The recovery proof the server checks (spec section 19.1): an Ed25519 signature by a key derived from
//! the account recovery key. The server holds only the public half.

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};

use crate::recovery::RecoveryKey;

fn signing_key(rk: &RecoveryKey) -> SigningKey {
    SigningKey::from_bytes(&rk.verifier_seed())
}

/// The 32 byte public key to store with the wrapped group key (`verifierPublicKey`).
pub fn verifier_public_key(rk: &RecoveryKey) -> [u8; 32] {
    signing_key(rk).verifying_key().to_bytes()
}

pub fn enroll_message(account_id: &str, nonce: &str, device_public_key: &str) -> String {
    format!("whimbrel recovery v1\n{account_id}\n{nonce}\n{device_public_key}")
}

/// `new_verifier_b64` is the exact string sent as the new `verifierPublicKey`.
pub fn replace_message(
    account_id: &str,
    nonce: &str,
    device_public_key: &str,
    new_verifier_b64: &str,
) -> String {
    format!(
        "whimbrel recovery replace v1\n{account_id}\n{nonce}\n{device_public_key}\n{new_verifier_b64}"
    )
}

/// Signature (64 bytes) proving the holder of the recovery key wants THIS device enrolled.
pub fn sign_enroll(
    rk: &RecoveryKey,
    account_id: &str,
    nonce: &str,
    device_public_key: &str,
) -> [u8; 64] {
    signing_key(rk)
        .sign(enroll_message(account_id, nonce, device_public_key).as_bytes())
        .to_bytes()
}

/// Signature by the CURRENT recovery key to replace the stored verifier.
pub fn sign_replace(
    rk: &RecoveryKey,
    account_id: &str,
    nonce: &str,
    device_public_key: &str,
    new_verifier_b64: &str,
) -> [u8; 64] {
    signing_key(rk)
        .sign(replace_message(account_id, nonce, device_public_key, new_verifier_b64).as_bytes())
        .to_bytes()
}

/// Standard base64 with padding, as the server's decoder accepts.
pub fn b64(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};
    use hkdf::Hkdf;
    use sha2::Sha256;

    fn verify(pk: &[u8; 32], msg: &str, sig: &[u8; 64]) -> bool {
        VerifyingKey::from_bytes(pk)
            .unwrap()
            .verify(msg.as_bytes(), &Signature::from_bytes(sig))
            .is_ok()
    }

    #[test]
    fn seed_is_hkdf_of_the_info_string_with_no_salt() {
        let rk = RecoveryKey::from_bytes([7u8; 32]);
        let mut seed = [0u8; 32];
        Hkdf::<Sha256>::new(None, &[7u8; 32])
            .expand(b"whimbrel recovery verifier v1", &mut seed)
            .unwrap();
        let want = SigningKey::from_bytes(&seed).verifying_key().to_bytes();
        assert_eq!(verifier_public_key(&rk), want);
    }

    #[test]
    fn enroll_signature_verifies_over_the_exact_message() {
        let rk = RecoveryKey::generate();
        let pk = verifier_public_key(&rk);
        let nonce = "ab".repeat(24);
        let sig = sign_enroll(&rk, "acct-1", &nonce, "DEVKEY=");
        let msg = format!("whimbrel recovery v1\nacct-1\n{nonce}\nDEVKEY=");
        assert!(verify(&pk, &msg, &sig));
        assert!(!verify(&pk, &msg.replace("acct-1", "acct-2"), &sig));
    }

    #[test]
    fn a_different_device_key_or_recovery_key_fails() {
        let rk = RecoveryKey::generate();
        let pk = verifier_public_key(&rk);
        let sig = sign_enroll(&rk, "a", "n", "DEV1");
        assert!(!verify(&pk, &enroll_message("a", "n", "DEV2"), &sig));
        let other = sign_enroll(&RecoveryKey::generate(), "a", "n", "DEV1");
        assert!(!verify(&pk, &enroll_message("a", "n", "DEV1"), &other));
    }

    #[test]
    fn replace_binds_the_new_verifier_exactly_as_sent_and_differs_from_enroll() {
        let rk = RecoveryKey::generate();
        let pk = verifier_public_key(&rk);
        let sig = sign_replace(&rk, "a", "n", "DEV", "NEWKEY==");
        assert!(verify(
            &pk,
            &replace_message("a", "n", "DEV", "NEWKEY=="),
            &sig
        ));
        assert!(!verify(
            &pk,
            &replace_message("a", "n", "DEV", "NEWKEY"),
            &sig
        ));
        assert!(!verify(&pk, &enroll_message("a", "n", "DEV"), &sig));
    }

    #[test]
    fn key_and_signature_are_raw_32_and_64_bytes() {
        let rk = RecoveryKey::generate();
        assert_eq!(verifier_public_key(&rk).len(), 32);
        assert_eq!(sign_enroll(&rk, "a", "n", "d").len(), 64);
        assert_eq!(b64(&[1, 2, 3]), "AQID");
    }
}
