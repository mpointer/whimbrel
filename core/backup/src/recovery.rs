//! The account recovery key: 32 random bytes shown as 24 words (spec section 8.2).
//!
//! This module holds the words, the typed-back check (section 8.3) and the key that wraps the group key.
//! The same wordlist and checksum as the library recovery key (`sealed::recovery`), so one set of screens
//! reads both. The Ed25519 verifier the server checks at recovery is a separate piece.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use hkdf::Hkdf;
use rand::RngCore;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::error::{BackupError, Result};

pub const INFO_WRAP: &[u8] = b"whimbrel recovery wrap v1";
/// The first byte of a wrapped group key. The server requires `recovery/put`'s `version` to equal it.
pub const WRAP_VERSION: u8 = 1;

pub struct RecoveryKey(Zeroizing<[u8; 32]>);

/// The local check of typed words (position of a bad word, never the word), for a screen that checks before it sends.
pub use sealed::recovery::{diagnose_words, WordsProblem};

impl RecoveryKey {
    pub fn generate() -> Self {
        let mut b = Zeroizing::new([0u8; 32]);
        rand::rngs::OsRng.fill_bytes(&mut *b);
        RecoveryKey(b)
    }

    pub fn from_bytes(b: [u8; 32]) -> Self {
        RecoveryKey(Zeroizing::new(b))
    }

    /// The 24 words, for the screen to show.
    pub fn to_words(&self) -> Vec<String> {
        sealed::recovery::key_to_words(&self.0)
    }

    /// Parses typed words (trimmed, any case). A wrong count, an unknown word or a bad checksum is one
    /// error, so a typo and a wrong key look the same.
    pub fn from_words(words: &[String]) -> Result<Self> {
        sealed::recovery::words_to_key(words)
            .map(RecoveryKey::from_bytes)
            .map_err(|_| BackupError::Invalid("those words are not a recovery key".into()))
    }

    /// The key sealed under a passphrase as file text (`whimbrel-account-recovery 1`), for "Save as file". The
    /// passphrase protects the file only, not the words or the QR code. Too short a passphrase is `Invalid`.
    pub fn sealed_file(&self, passphrase: &str) -> Result<String> {
        sealed::recovery::make_account_recovery_file(&self.0, passphrase)
            .map_err(|e| BackupError::Invalid(e.to_string()))
    }

    /// Opens a file made by [`RecoveryKey::sealed_file`]. A wrong passphrase and a damaged file look the same.
    pub fn from_sealed_file(file: &str, passphrase: &str) -> Result<Self> {
        sealed::recovery::open_account_recovery_file(file, passphrase)
            .map(RecoveryKey::from_bytes)
            .map_err(|_| BackupError::Invalid("that file or passphrase does not open a recovery key".into()))
    }

    /// The 32 byte seed of the recovery verifier: `HKDF-SHA256(key, info = "whimbrel recovery verifier v1")`,
    /// no salt (server contract, spec section 19.1).
    pub(crate) fn verifier_seed(&self) -> Zeroizing<[u8; 32]> {
        let hk = Hkdf::<Sha256>::new(None, &*self.0);
        let mut k = Zeroizing::new([0u8; 32]);
        hk.expand(b"whimbrel recovery verifier v1", &mut *k)
            .expect("32 bytes is a valid HKDF output length");
        k
    }

    fn wrap_key(&self) -> Zeroizing<[u8; 32]> {
        let hk = Hkdf::<Sha256>::new(None, &*self.0);
        let mut k = Zeroizing::new([0u8; 32]);
        hk.expand(INFO_WRAP, &mut *k)
            .expect("32 bytes is a valid HKDF output length");
        k
    }

    /// The group key, locked: `version || nonce || ChaCha20-Poly1305`, with the account id as
    /// associated data. About 61 bytes; this is what the server stores.
    pub fn wrap_group_key(&self, group_key: &sync::GroupKey, account_id: &str) -> Vec<u8> {
        let k = self.wrap_key();
        let cipher = ChaCha20Poly1305::new(Key::from_slice(&*k));
        let mut nonce = [0u8; 12];
        rand::rngs::OsRng.fill_bytes(&mut nonce);
        let gk = Zeroizing::new(group_key.to_bytes());
        let ct = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &*gk,
                    aad: account_id.as_bytes(),
                },
            )
            .expect("encryption cannot fail for well-formed input");
        let mut out = vec![WRAP_VERSION];
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
        out
    }

    /// Opens a wrapped group key. A wrong recovery key, a wrong account or a damaged blob all fail the same way.
    pub fn unwrap_group_key(&self, blob: &[u8], account_id: &str) -> Result<sync::GroupKey> {
        if blob.len() != 1 + 12 + 32 + 16 || blob[0] != WRAP_VERSION {
            return Err(BackupError::Tampered("recovery blob"));
        }
        let k = self.wrap_key();
        let cipher = ChaCha20Poly1305::new(Key::from_slice(&*k));
        let pt = Zeroizing::new(
            cipher
                .decrypt(
                    Nonce::from_slice(&blob[1..13]),
                    Payload {
                        msg: &blob[13..],
                        aad: account_id.as_bytes(),
                    },
                )
                .map_err(|_| BackupError::Tampered("recovery blob"))?,
        );
        let arr: [u8; 32] = pt
            .as_slice()
            .try_into()
            .map_err(|_| BackupError::Tampered("recovery blob"))?;
        Ok(sync::GroupKey::from_bytes(arr))
    }
}

impl std::fmt::Debug for RecoveryKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RecoveryKey(<redacted>)")
    }
}

/// Three positions (1-based) of the 24 words to ask the person to type back, chosen at random and
/// distinct, in ascending order (spec section 8.3).
pub fn pick_check_positions() -> [usize; 3] {
    let mut picked: Vec<usize> = Vec::new();
    while picked.len() < 3 {
        let p = 1 + (rand::random::<u32>() % 24) as usize;
        if !picked.contains(&p) {
            picked.push(p);
        }
    }
    picked.sort_unstable();
    [picked[0], picked[1], picked[2]]
}

/// Whether the typed words match those positions of `words` (case and surrounding space ignored).
pub fn check_typed_words(words: &[String], positions: &[usize; 3], typed: &[String; 3]) -> bool {
    positions.iter().zip(typed).all(|(p, t)| {
        words
            .get(p - 1)
            .is_some_and(|w| w.trim().eq_ignore_ascii_case(t.trim()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_file_opens_to_the_same_words() {
        let k = RecoveryKey::generate();
        let file = k.sealed_file("a long enough passphrase").unwrap();
        assert!(!file.contains(&k.to_words().join(" ")));
        let back = RecoveryKey::from_sealed_file(&file, "a long enough passphrase").unwrap();
        assert_eq!(back.to_words(), k.to_words());
        assert!(RecoveryKey::from_sealed_file(&file, "another long passphrase").is_err());
        assert!(k.sealed_file("short").is_err());
    }

    #[test]
    fn words_round_trip_and_reject_typos() {
        let k = RecoveryKey::generate();
        let w = k.to_words();
        assert_eq!(w.len(), 24);
        let back = RecoveryKey::from_words(
            &w.iter()
                .map(|s| format!(" {} ", s.to_uppercase()))
                .collect::<Vec<_>>(),
        )
        .unwrap();
        assert_eq!(back.0.as_slice(), k.0.as_slice());
        let mut bad = w.clone();
        bad[3] = "zzzz".into();
        assert!(RecoveryKey::from_words(&bad).is_err());
        let mut swapped = w.clone();
        swapped.swap(0, 1);
        if swapped != w {
            assert!(
                RecoveryKey::from_words(&swapped).is_err(),
                "checksum catches a swap"
            );
        }
        assert!(RecoveryKey::from_words(&w[..23]).is_err());
    }

    #[test]
    fn wrapped_group_key_opens_only_with_the_right_key_and_account() {
        let rk = RecoveryKey::generate();
        let gk = sync::GroupKey::from_bytes([9u8; 32]);
        let blob = rk.wrap_group_key(&gk, "acct");
        assert_eq!(blob.len(), 61);
        assert_eq!(
            rk.unwrap_group_key(&blob, "acct").unwrap().to_bytes(),
            [9u8; 32]
        );
        assert!(RecoveryKey::generate()
            .unwrap_group_key(&blob, "acct")
            .is_err());
        assert!(rk.unwrap_group_key(&blob, "other").is_err());
        let mut flipped = blob.clone();
        flipped[20] ^= 1;
        assert!(rk.unwrap_group_key(&flipped, "acct").is_err());
        assert!(rk.unwrap_group_key(&blob[..60], "acct").is_err());
    }

    #[test]
    fn the_typed_back_check() {
        let k = RecoveryKey::generate();
        let w = k.to_words();
        let pos = pick_check_positions();
        assert!(pos[0] < pos[1] && pos[1] < pos[2] && pos[2] <= 24);
        let right = [
            w[pos[0] - 1].clone(),
            w[pos[1] - 1].to_uppercase(),
            format!(" {} ", w[pos[2] - 1]),
        ];
        assert!(check_typed_words(&w, &pos, &right));
        let wrong = [w[pos[0] - 1].clone(), "nope".into(), w[pos[2] - 1].clone()];
        assert!(!check_typed_words(&w, &pos, &wrong));
    }
}
