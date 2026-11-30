//! Backup keys, derived from the account's group key (spec section 3.3).
//!
//! `K_dedup` names chunks (an HMAC of their contents, so equal contents get equal ids and nobody
//! without the key can confirm a guess about a chunk). `K_backup` encrypts them. Both come from HKDF
//! of the group key with the info strings the spec fixes.

use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroizing;

pub const INFO_DEDUP: &[u8] = b"whimbrel backup dedup v1";
pub const INFO_CHUNK: &[u8] = b"whimbrel backup chunk v1";

pub struct BackupKeys {
    dedup: Zeroizing<[u8; 32]>,
    chunk: Zeroizing<[u8; 32]>,
}

impl BackupKeys {
    /// The keys for an account whose devices share `group_key`.
    pub fn from_group_key(group_key: &sync::GroupKey) -> Self {
        Self::from_root(&Zeroizing::new(group_key.to_bytes()))
    }

    /// The keys for a file backup made with a random 32-byte root that is itself sealed under a
    /// passphrase (a person with no group key; see `file::FileProtection`).
    pub fn from_root(root: &[u8; 32]) -> Self {
        let hk = Hkdf::<Sha256>::new(None, root);
        let mut dedup = Zeroizing::new([0u8; 32]);
        let mut chunk = Zeroizing::new([0u8; 32]);
        hk.expand(INFO_DEDUP, &mut *dedup)
            .expect("32 bytes is a valid HKDF output length");
        hk.expand(INFO_CHUNK, &mut *chunk)
            .expect("32 bytes is a valid HKDF output length");
        BackupKeys { dedup, chunk }
    }

    pub(crate) fn dedup(&self) -> &[u8; 32] {
        &self.dedup
    }
    pub(crate) fn chunk(&self) -> &[u8; 32] {
        &self.chunk
    }
}

impl std::fmt::Debug for BackupKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BackupKeys(<redacted>)")
    }
}
