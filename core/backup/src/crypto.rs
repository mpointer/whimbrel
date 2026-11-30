//! Chunk and manifest encryption.
//!
//! * Chunk id = HMAC-SHA256(`K_dedup`, plaintext chunk), 64 hex characters.
//! * A chunk is stored as `version (1) || nonce (12) || ChaCha20-Poly1305(zstd(plaintext))`, under the
//!   subkey `HKDF(K_backup, chunk id)`, with associated data `account id || format || chunk id`, so a
//!   chunk cannot be moved to another account, another id or another format without failing to open.
//! * The manifest is sealed the same way under the id `manifest`, so it also cannot be passed off as a
//!   chunk (and the reverse).

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use rand::RngCore;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::error::{BackupError, Result};
use crate::keys::BackupKeys;

/// The sealed-object format byte. Bumped only for an incompatible change.
pub const SEALED_VERSION: u8 = 1;
/// A decompressed chunk larger than this is refused (an untrusted file cannot make us allocate more).
pub const MAX_CHUNK_RAW_BYTES: usize = 512 * 1024 * 1024;
/// A sealed chunk larger than this is refused outright.
pub const MAX_SEALED_BYTES: usize = 256 * 1024 * 1024;
pub const MANIFEST_OBJECT_ID: &str = "manifest";
const ZSTD_LEVEL: i32 = 3;

pub fn chunk_id(keys: &BackupKeys, plaintext: &[u8]) -> String {
    let mut mac =
        <Hmac<Sha256> as Mac>::new_from_slice(keys.dedup()).expect("HMAC takes any key length");
    mac.update(plaintext);
    hex::encode(mac.finalize().into_bytes())
}

pub fn is_chunk_id(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn subkey(keys: &BackupKeys, object_id: &str) -> Zeroizing<[u8; 32]> {
    let hk = Hkdf::<Sha256>::new(None, keys.chunk());
    let mut out = Zeroizing::new([0u8; 32]);
    hk.expand(object_id.as_bytes(), &mut *out)
        .expect("32 bytes is a valid HKDF output length");
    out
}

fn aad(account_id: &str, object_id: &str) -> Vec<u8> {
    let mut a = Vec::with_capacity(account_id.len() + object_id.len() + 4);
    a.extend_from_slice(account_id.as_bytes());
    a.push(0);
    a.push(SEALED_VERSION);
    a.push(0);
    a.extend_from_slice(object_id.as_bytes());
    a
}

fn seal(keys: &BackupKeys, account_id: &str, object_id: &str, compressed: &[u8]) -> Vec<u8> {
    let sk = subkey(keys, object_id);
    let cipher = ChaCha20Poly1305::new(Key::from_slice(&*sk));
    let mut nonce = [0u8; 12];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let ct = cipher
        .encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: compressed,
                aad: &aad(account_id, object_id),
            },
        )
        .expect("ChaCha20Poly1305 encryption cannot fail for well-formed input");
    let mut out = Vec::with_capacity(1 + 12 + ct.len());
    out.push(SEALED_VERSION);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    out
}

fn open(keys: &BackupKeys, account_id: &str, object_id: &str, sealed: &[u8]) -> Result<Vec<u8>> {
    if sealed.len() < 1 + 12 + 16 || sealed.len() > MAX_SEALED_BYTES {
        return Err(BackupError::Tampered("size"));
    }
    if sealed[0] != SEALED_VERSION {
        return Err(BackupError::Tampered("version"));
    }
    let sk = subkey(keys, object_id);
    let cipher = ChaCha20Poly1305::new(Key::from_slice(&*sk));
    cipher
        .decrypt(
            Nonce::from_slice(&sealed[1..13]),
            Payload {
                msg: &sealed[13..],
                aad: &aad(account_id, object_id),
            },
        )
        .map_err(|_| BackupError::Tampered("authentication"))
}

fn compress(plain: &[u8]) -> Result<Vec<u8>> {
    Ok(zstd::bulk::compress(plain, ZSTD_LEVEL)?)
}

fn decompress(compressed: &[u8]) -> Result<Vec<u8>> {
    zstd::bulk::decompress(compressed, MAX_CHUNK_RAW_BYTES)
        .map_err(|_| BackupError::Tampered("decompression"))
}

/// Compresses and seals one chunk whose id is `id`.
pub fn seal_chunk(
    keys: &BackupKeys,
    account_id: &str,
    id: &str,
    plaintext: &[u8],
) -> Result<Vec<u8>> {
    debug_assert!(is_chunk_id(id));
    Ok(seal(keys, account_id, id, &compress(plaintext)?))
}

/// Opens a sealed chunk and checks that its contents hash to `id` (so a chunk cannot be swapped for
/// another one that was sealed under the same key).
pub fn open_chunk(keys: &BackupKeys, account_id: &str, id: &str, sealed: &[u8]) -> Result<Vec<u8>> {
    if !is_chunk_id(id) {
        return Err(BackupError::Format("bad chunk id".into()));
    }
    let plain = decompress(&open(keys, account_id, id, sealed)?)?;
    if chunk_id(keys, &plain) != id {
        return Err(BackupError::Tampered("chunk id"));
    }
    Ok(plain)
}

pub fn seal_manifest(keys: &BackupKeys, account_id: &str, json: &[u8]) -> Result<Vec<u8>> {
    Ok(seal(keys, account_id, MANIFEST_OBJECT_ID, &compress(json)?))
}

pub fn open_manifest(keys: &BackupKeys, account_id: &str, sealed: &[u8]) -> Result<Vec<u8>> {
    decompress(&open(keys, account_id, MANIFEST_OBJECT_ID, sealed)?)
}
