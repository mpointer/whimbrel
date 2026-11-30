//! Cryptographic primitives for multi-device sync
//! (docs/superpowers/specs/2026-07-29-multi-device-sync-accounts-design.md).
//!
//! This crate implements only the cryptographic core: device keypairs, the
//! shared group encryption key, key-wrapping between devices, and payload
//! encryption. Networking, Turso, and the Cloudflare Worker are separate,
//! later work — nothing here talks to the network or touches disk.

mod comparison_code;
pub use comparison_code::device_comparison_code;

use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, KeyInit, Nonce};
use hkdf::Hkdf;
use rand::rngs::OsRng;
use rand::RngCore;
use sha2::Sha256;
use std::fmt;
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::{Zeroize, Zeroizing};

/// A device's long-term X25519 keypair, used to wrap/unwrap the shared
/// group encryption key during device enrollment. Not used to encrypt
/// payloads directly — see `GroupKey` for that.
pub struct DeviceKeypair {
    secret: StaticSecret,
    public: PublicKey,
}

impl DeviceKeypair {
    /// Generates a fresh random keypair using the OS CSPRNG.
    pub fn generate() -> Self {
        let secret = StaticSecret::random_from_rng(OsRng);
        let public = PublicKey::from(&secret);
        DeviceKeypair { secret, public }
    }

    /// The public key, safe to share with other devices and the server.
    pub fn public_key_bytes(&self) -> [u8; 32] {
        self.public.to_bytes()
    }

    /// The private key bytes, for the caller to persist in secure storage
    /// (e.g. the macOS Keychain). Never send these anywhere.
    pub fn to_secret_bytes(&self) -> [u8; 32] {
        self.secret.to_bytes()
    }

    /// Reconstructs a keypair from previously-persisted private key bytes.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        let secret = StaticSecret::from(bytes);
        let public = PublicKey::from(&secret);
        DeviceKeypair { secret, public }
    }

    fn diffie_hellman(
        &self,
        their_public: &[u8; 32],
    ) -> Result<Zeroizing<[u8; 32]>, SyncCryptoError> {
        let their_public = PublicKey::from(*their_public);
        let shared = self.secret.diffie_hellman(&their_public);
        if !shared.was_contributory() {
            return Err(SyncCryptoError);
        }
        Ok(Zeroizing::new(shared.to_bytes()))
    }
}

/// The symmetric key shared by every device in a user's account, used to
/// encrypt/decrypt synced payloads. Generated once by the first device
/// enrolled into an account and distributed to later devices via
/// `wrap_group_key`/`unwrap_group_key`.
pub struct GroupKey([u8; 32]);

impl GroupKey {
    /// Generates a fresh random group key using the OS CSPRNG.
    pub fn generate() -> Self {
        let mut bytes = [0u8; 32];
        OsRng.fill_bytes(&mut bytes);
        GroupKey(bytes)
    }

    /// The raw key bytes, for the caller to persist in secure storage.
    pub fn to_bytes(&self) -> [u8; 32] {
        self.0
    }

    /// Reconstructs a group key from previously-persisted bytes.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        GroupKey(bytes)
    }
}

impl Drop for GroupKey {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

fn derive_wrap_key(shared_secret: &[u8; 32]) -> Zeroizing<[u8; 32]> {
    let hk = Hkdf::<Sha256>::new(None, shared_secret);
    let mut okm = Zeroizing::new([0u8; 32]);
    hk.expand(b"kestrel-sync-group-key-wrap", &mut *okm)
        .expect("32 bytes is a valid HKDF-SHA256 output length");
    okm
}

/// A group key, encrypted for one specific recipient device's public key.
/// Deliberately carries no claim about who sent it — the caller must supply
/// the expected sender's public key from an already-trusted source (e.g. the
/// enrollment flow's authenticated approval channel), never trust a field
/// embedded in this untrusted blob about its own provenance.
pub struct WrappedGroupKey {
    pub nonce: [u8; 12],
    pub ciphertext: Vec<u8>,
}

/// Returned when decryption, unwrapping, or a key-agreement check fails —
/// deliberately carries no detail (wrong key, tampered ciphertext, wrong
/// AAD, wrong format version, and a rejected low-order public key all look
/// identical to a caller, which is correct: don't leak which part failed).
#[derive(Debug)]
pub struct SyncCryptoError;

impl fmt::Display for SyncCryptoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "sync crypto operation failed")
    }
}

impl std::error::Error for SyncCryptoError {}

/// Wraps `group_key` so only the device holding `recipient_public_key`'s
/// matching private key can recover it, given the correct sender public key
/// separately. Fails if `recipient_public_key` is a low-order point (a
/// degenerate Diffie-Hellman result an attacker could predict).
pub fn wrap_group_key(
    sender: &DeviceKeypair,
    recipient_public_key: &[u8; 32],
    group_key: &GroupKey,
) -> Result<WrappedGroupKey, SyncCryptoError> {
    let shared = sender.diffie_hellman(recipient_public_key)?;
    let wrap_key = derive_wrap_key(&shared);
    let cipher = ChaCha20Poly1305::new(Key::from_slice(&*wrap_key));
    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);
    let ciphertext = cipher
        .encrypt(nonce, group_key.to_bytes().as_ref())
        .expect("ChaCha20Poly1305 encryption of a 32-byte plaintext cannot fail");
    Ok(WrappedGroupKey {
        nonce: nonce_bytes,
        ciphertext,
    })
}

/// Recovers the group key from a `WrappedGroupKey`. `sender_public_key` must
/// come from an already-trusted source the caller has independently
/// verified (e.g. "this is the device I requested approval from") — never
/// from a field inside the wrapped blob itself, which an attacker controls.
/// Fails if `recipient` is not the device the key was wrapped for, if
/// `sender_public_key` doesn't match who actually wrapped it, if the
/// ciphertext was tampered with, or if `sender_public_key` is a low-order
/// point.
pub fn unwrap_group_key(
    recipient: &DeviceKeypair,
    sender_public_key: &[u8; 32],
    wrapped: &WrappedGroupKey,
) -> Result<GroupKey, SyncCryptoError> {
    let shared = recipient.diffie_hellman(sender_public_key)?;
    let wrap_key = derive_wrap_key(&shared);
    let cipher = ChaCha20Poly1305::new(Key::from_slice(&*wrap_key));
    let nonce = Nonce::from_slice(&wrapped.nonce);
    let plaintext = Zeroizing::new(
        cipher
            .decrypt(nonce, wrapped.ciphertext.as_ref())
            .map_err(|_| SyncCryptoError)?,
    );
    let bytes: [u8; 32] = plaintext
        .as_slice()
        .try_into()
        .map_err(|_| SyncCryptoError)?;
    Ok(GroupKey::from_bytes(bytes))
}

const PAYLOAD_FORMAT_VERSION: u8 = 1;

/// Format 2: the plaintext is one zstd frame, compressed BEFORE it is encrypted (ciphertext does
/// not compress). Builds that predate it reject any version byte but 1, and a row they reject is
/// lost to them, so a writer only produces format 2 once every device on the account has announced
/// it can read it (`zstd_capability`, see the sync engine). Every build from this one on reads both.
const PAYLOAD_FORMAT_ZSTD: u8 = 2;

/// The most a format 2 payload may expand to. Real rows are a few KB (a long transcript is well
/// under a MB); this bound only stops a decompression bomb from a peer or a hostile relay.
pub const MAX_DECOMPRESSED_PAYLOAD_BYTES: usize = 32 * 1024 * 1024;

/// Plaintexts shorter than this are not worth a frame header and a CPU round trip.
const MIN_COMPRESS_BYTES: usize = 256;

/// Smallest padded frame: below this every compressed row looks the same size.
const MIN_BUCKET_BYTES: usize = 128;

/// zstd level 3 (the library default): about 3x faster than level 9 for roughly 5% worse ratio on
/// JSON text, which matters on a phone.
const ZSTD_LEVEL: i32 = 3;

/// An opaque per-record tag the relay can use to compact superseded rows:
/// HMAC-SHA256, keyed with an HKDF subkey of the group key, over
/// `u32_be(len(device_id)) || device_id || u32_be(len(identity)) || identity`
/// (the `content_row_aad` length-prefix style), truncated to 16 bytes and
/// base64-encoded (always 24 characters).
///
/// - The tag is not part of the AEAD AAD (spec D4); it is a separate column.
/// - The server learns version linkage only: which of one device's rows are
///   versions of the same record. It never learns the identity itself, and
///   the device id in the input keeps two devices' rows unlinkable.
/// - A group-key change gives new tags, so compaction stops matching the old
///   rows. It never deletes the wrong row.
pub fn entity_tag(group_key: &GroupKey, device_id: &str, identity: &str) -> String {
    use base64::Engine;
    use hkdf::hmac::{Hmac, Mac};

    let ikm = Zeroizing::new(group_key.to_bytes());
    let mut k_tag = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(None, &*ikm)
        .expand(b"whimbrel sync entity_tag v1", &mut *k_tag)
        .expect("32 bytes is a valid HKDF-SHA256 output length");
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&*k_tag)
        .expect("HMAC-SHA256 accepts a key of any length");
    for field in [device_id.as_bytes(), identity.as_bytes()] {
        mac.update(&(field.len() as u32).to_be_bytes());
        mac.update(field);
    }
    let digest = mac.finalize().into_bytes();
    base64::engine::general_purpose::STANDARD.encode(&digest[..16])
}

/// An opaque keyed tag for an item kind, so the relay can filter rows by kind
/// at the query without ever reading the kind. Same construction and encoding
/// as `entity_tag` (HKDF subkey of the group key, HMAC-SHA256 truncated to 16
/// bytes, base64), but with its own HKDF label and the input
/// `u32_be(len(kind)) || kind` only (no device id: every device must derive the
/// same tag for a kind). A group-key change gives new tags.
pub fn kind_tag(group_key: &GroupKey, kind: &str) -> String {
    use base64::Engine;
    use hkdf::hmac::{Hmac, Mac};

    let ikm = Zeroizing::new(group_key.to_bytes());
    let mut k_tag = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(None, &*ikm)
        .expand(b"whimbrel sync kind_tag v1", &mut *k_tag)
        .expect("32 bytes is a valid HKDF-SHA256 output length");
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&*k_tag)
        .expect("HMAC-SHA256 accepts a key of any length");
    mac.update(&(kind.len() as u32).to_be_bytes());
    mac.update(kind.as_bytes());
    let digest = mac.finalize().into_bytes();
    base64::engine::general_purpose::STANDARD.encode(&digest[..16])
}

/// The calendar source class of an `items` row, one input of `slice_tag`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceClass {
    /// Any kind other than `calendar_event`.
    None,
    /// A `calendar_event` whose source is empty or `google_calendar`.
    Google,
    /// A `calendar_event` from any other source.
    Other,
}

/// Latest month bucket (months since 2000-01, UTC); later dates land here.
pub const MAX_MONTH_BUCKET: u16 = 359;

/// The class of an item: for `calendar_event`, `Google` when the source is
/// empty (after trimming) or `google_calendar`, otherwise `Other`; `None` for
/// every other kind.
pub fn source_class(kind: &str, source: Option<&str>) -> SourceClass {
    if kind != "calendar_event" {
        return SourceClass::None;
    }
    match source.map(str::trim) {
        Option::None => SourceClass::Google,
        Some(s) if s.is_empty() || s == "google_calendar" => SourceClass::Google,
        Some(_) => SourceClass::Other,
    }
}

/// Whole UTC months from 2000-01 to the month of `ts_unix_ms`, clamped to
/// `0..=MAX_MONTH_BUCKET`. Boundaries fall at UTC midnight on the 1st.
pub fn month_bucket(ts_unix_ms: i64) -> u16 {
    // Days since 1970-01-01 to (year, month), days-from-civil inverse.
    let days = ts_unix_ms.div_euclid(86_400_000);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let months = (year - 2000) * 12 + (month - 1);
    months.clamp(0, i64::from(MAX_MONTH_BUCKET)) as u16
}

/// An opaque keyed tag for an item's kind, calendar source class and UTC
/// month, so the relay can filter rows by slice without reading any of them.
/// Same construction and encoding as `kind_tag` (HKDF subkey of the group key,
/// HMAC-SHA256 truncated to 16 bytes, base64) with its own HKDF label and the
/// input `u32_be(len(kind)) || kind || class byte || u16_be(month)`. No device
/// id: every device derives the same tag. A group-key change gives new tags.
pub fn slice_tag(
    group_key: &GroupKey,
    kind: &str,
    source_class: SourceClass,
    month: u16,
) -> String {
    use base64::Engine;
    use hkdf::hmac::{Hmac, Mac};

    let ikm = Zeroizing::new(group_key.to_bytes());
    let mut k_tag = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(None, &*ikm)
        .expand(b"whimbrel sync slice_tag v1", &mut *k_tag)
        .expect("32 bytes is a valid HKDF-SHA256 output length");
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&*k_tag)
        .expect("HMAC-SHA256 accepts a key of any length");
    mac.update(&(kind.len() as u32).to_be_bytes());
    mac.update(kind.as_bytes());
    mac.update(&[match source_class {
        SourceClass::None => 0u8,
        SourceClass::Google => 1,
        SourceClass::Other => 2,
    }]);
    mac.update(&month.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    base64::engine::general_purpose::STANDARD.encode(&digest[..16])
}

/// Encrypts arbitrary payload bytes (a serialized `capture_item`, `meeting`,
/// `transcript_segment`, or `summary` row) under the group key. `aad`
/// (additional authenticated data — e.g. `account_id || device_id ||
/// sequence_number`) is authenticated but not encrypted: it binds this
/// ciphertext to the context it belongs to, so a party with write access to
/// the sync store cannot move, duplicate, or replay it into a different
/// row without decryption failing. The caller is responsible for
/// serializing the payload and choosing `aad` — this function only handles
/// bytes. Returns `version (1 byte) || nonce (12 bytes) || ciphertext`,
/// ready to upload as one blob.
pub fn encrypt_payload(group_key: &GroupKey, plaintext: &[u8], aad: &[u8]) -> Vec<u8> {
    seal(group_key, PAYLOAD_FORMAT_VERSION, plaintext, aad)
}

/// [`encrypt_payload`], but compresses the plaintext with zstd first (format 2) when that makes
/// the blob smaller. Short or incompressible input falls back to format 1, so the result is never
/// larger than `encrypt_payload`'s. Call this only once every device that will read the row can
/// decode format 2; older builds cannot (see [`PAYLOAD_FORMAT_ZSTD`]).
///
/// Threat model (CRIME / BREACH style length side channel). The relay sees every ciphertext
/// length. An outsider can put text into a row that also holds a secret (an email they send, a
/// page on screen, an invite title), so the compressed length would leak how well their guess
/// matches the secret. Compression is therefore NOT applied to row types selectively: nearly
/// every row Whimbrel syncs (captures, emails, transcripts, calendar, people) carries text an
/// outsider can shape, so excluding them would leave nothing to compress. Instead the compressed
/// frame is padded to the next power of two (a zstd skippable frame, ignored by the decoder)
/// before encryption, so the relay learns only log2 of the compressed size, never the exact
/// size. If padding would not leave the blob smaller than the plain form, format 1 is used
/// (its length is the plaintext length, as before this change).
///
/// What this does not do: it blunts, it does not eliminate. An attacker who can also vary filler
/// in the same row can still probe where a bucket boundary falls, which costs far more guesses and
/// reveals far less per guess than exact lengths. Rows are compressed one at a time, so a guess
/// can only be compared with the secrets inside the same row.
pub fn encrypt_payload_compressed(group_key: &GroupKey, plaintext: &[u8], aad: &[u8]) -> Vec<u8> {
    if plaintext.len() >= MIN_COMPRESS_BYTES {
        if let Ok(mut frame) = zstd::bulk::compress(plaintext, ZSTD_LEVEL) {
            pad_to_bucket(&mut frame);
            if frame.len() < plaintext.len() {
                return seal(group_key, PAYLOAD_FORMAT_ZSTD, &frame, aad);
            }
        }
    }
    seal(group_key, PAYLOAD_FORMAT_VERSION, plaintext, aad)
}

/// Appends a zstd skippable frame (magic, little-endian size, zeros) so the total is a power of
/// two. A skippable frame is at least 8 bytes; when the gap is smaller the next bucket is used.
fn pad_to_bucket(frame: &mut Vec<u8>) {
    let len = frame.len();
    let mut target = len.next_power_of_two().max(MIN_BUCKET_BYTES);
    if target == len {
        return;
    }
    if target - len < 8 {
        target *= 2;
    }
    let body = (target - len - 8) as u32;
    frame.extend_from_slice(&[0x50, 0x2A, 0x4D, 0x18]);
    frame.extend_from_slice(&body.to_le_bytes());
    frame.resize(target, 0);
}

/// The associated data actually authenticated: format 2 appends its version byte, so flipping the
/// (unauthenticated) version byte of a stored blob fails the tag check instead of reaching the
/// decompressor. Format 1 keeps the caller's AAD exactly, as older builds expect.
fn effective_aad(version: u8, aad: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    if version == PAYLOAD_FORMAT_VERSION {
        std::borrow::Cow::Borrowed(aad)
    } else {
        let mut v = Vec::with_capacity(aad.len() + 1);
        v.extend_from_slice(aad);
        v.push(version);
        std::borrow::Cow::Owned(v)
    }
}

fn seal(group_key: &GroupKey, version: u8, body: &[u8], aad: &[u8]) -> Vec<u8> {
    let key_bytes = Zeroizing::new(group_key.to_bytes());
    let cipher = ChaCha20Poly1305::new(Key::from_slice(&*key_bytes));
    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);
    let aad = effective_aad(version, aad);
    let ciphertext = cipher
        .encrypt(nonce, Payload { msg: body, aad: &aad })
        .expect("ChaCha20Poly1305 encryption cannot fail for well-formed input");
    let mut out = Vec::with_capacity(1 + nonce_bytes.len() + ciphertext.len());
    out.push(version);
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ciphertext);
    out
}

/// Decrypts a blob produced by `encrypt_payload`. `aad` must exactly match
/// what was passed to `encrypt_payload` for this blob. Fails if the blob is
/// too short, the format version is unrecognized, the group key is wrong,
/// the AAD doesn't match, or the ciphertext was tampered with.
pub fn decrypt_payload(
    group_key: &GroupKey,
    versioned_nonce_and_ciphertext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, SyncCryptoError> {
    if versioned_nonce_and_ciphertext.len() < 1 + 12 {
        return Err(SyncCryptoError);
    }
    let (version, rest) = versioned_nonce_and_ciphertext.split_at(1);
    let version = version[0];
    if version != PAYLOAD_FORMAT_VERSION && version != PAYLOAD_FORMAT_ZSTD {
        return Err(SyncCryptoError);
    }
    let (nonce_bytes, ciphertext) = rest.split_at(12);
    let key_bytes = Zeroizing::new(group_key.to_bytes());
    let cipher = ChaCha20Poly1305::new(Key::from_slice(&*key_bytes));
    let nonce = Nonce::from_slice(nonce_bytes);
    let aad = effective_aad(version, aad);
    let body = cipher
        .decrypt(nonce, Payload { msg: ciphertext, aad: &aad })
        .map_err(|_| SyncCryptoError)?;
    if version == PAYLOAD_FORMAT_VERSION {
        return Ok(body);
    }
    decompress_bounded(&body)
}

/// Inflates one zstd frame, refusing to produce more than [`MAX_DECOMPRESSED_PAYLOAD_BYTES`].
/// Streams through a reader capped one byte past the limit, so a bomb is never fully allocated
/// (the frame header's declared size is not trusted).
fn decompress_bounded(frame: &[u8]) -> Result<Vec<u8>, SyncCryptoError> {
    use std::io::Read;
    let decoder = zstd::stream::read::Decoder::new(frame).map_err(|_| SyncCryptoError)?;
    let mut out = Vec::new();
    decoder
        .take(MAX_DECOMPRESSED_PAYLOAD_BYTES as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|_| SyncCryptoError)?;
    if out.len() > MAX_DECOMPRESSED_PAYLOAD_BYTES {
        return Err(SyncCryptoError);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    fn sample_json() -> Vec<u8> {
        let mut v = String::from("{\"body_text\":\"");
        for i in 0..200 {
            v.push_str(&format!("Meeting note {i}: we agreed to ship the sync change on Thursday. "));
        }
        v.push_str("\"}");
        v.into_bytes()
    }

    #[test]
    fn compressed_payload_round_trips_and_is_smaller() {
        let key = crate::GroupKey::from_bytes([3; 32]);
        let plain = sample_json();
        let aad = b"dev|7|items";
        let plain_blob = crate::encrypt_payload(&key, &plain, aad);
        let blob = crate::encrypt_payload_compressed(&key, &plain, aad);
        assert_eq!(blob[0], 2);
        assert!(blob.len() * 3 < plain_blob.len(), "{} vs {}", blob.len(), plain_blob.len());
        assert_eq!(crate::decrypt_payload(&key, &blob, aad).unwrap(), plain);
        // Wrong AAD or key still fails.
        assert!(crate::decrypt_payload(&key, &blob, b"dev|8|items").is_err());
        assert!(crate::decrypt_payload(&crate::GroupKey::from_bytes([4; 32]), &blob, aad).is_err());
    }

    /// The padding that hides the exact compressed size: every format 2 blob body is a power of two,
    /// so texts that compress differently land in the same bucket and the relay sees only the bucket.
    #[test]
    fn compressed_length_is_padded_to_a_power_of_two() {
        let key = crate::GroupKey::from_bytes([3; 32]);
        let overhead = 1 + 12 + 16; // version, nonce, tag
        let mut lens = std::collections::BTreeSet::new();
        for n in [256usize, 300, 500, 1000, 2000, 5000, 20_000] {
            let text: String = (0..n).map(|i| char::from(b'a' + ((i * i / 7 + i / 3) % 26) as u8)).collect();
            let blob = crate::encrypt_payload_compressed(&key, text.as_bytes(), b"a");
            if blob[0] == 2 {
                let body = blob.len() - overhead;
                assert!(body.is_power_of_two(), "{n}: {body}");
                lens.insert(body);
            }
            assert_eq!(crate::decrypt_payload(&key, &blob, b"a").unwrap(), text.as_bytes());
        }
        // Two secrets of different compressibility next to the same guess seal to the same size.
        let guess = "password=hunter2 ".repeat(20);
        let hit = format!("{guess}{}", "token: password=hunter2 ".repeat(2));
        let miss = format!("{guess}{}", "token: pa55w0rd=zq8vk1 ".repeat(2));
        let (h, m) = (
            crate::encrypt_payload_compressed(&key, hit.as_bytes(), b"a"),
            crate::encrypt_payload_compressed(&key, miss.as_bytes(), b"a"),
        );
        assert_eq!(h.len(), m.len(), "a better guess must not change the size");
        // Padding is invisible to the reader, including the smallest bucket and the exact-fit case.
        for n in 200..700usize {
            let text: Vec<u8> = (0..n).map(|i| b"abcde fghij\n"[(i * 7 + i / 5) % 12]).collect();
            let blob = crate::encrypt_payload_compressed(&key, &text, b"a");
            assert_eq!(crate::decrypt_payload(&key, &blob, b"a").unwrap(), text, "{n}");
        }
    }

    #[test]
    fn short_or_incompressible_payloads_stay_format_one() {
        let key = crate::GroupKey::from_bytes([3; 32]);
        let short = crate::encrypt_payload_compressed(&key, b"1", b"a");
        assert_eq!(short[0], 1);
        let mut noise = vec![0u8; 4096];
        rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut noise);
        let blob = crate::encrypt_payload_compressed(&key, &noise, b"a");
        assert_eq!(blob[0], 1);
        assert_eq!(crate::decrypt_payload(&key, &blob, b"a").unwrap(), noise);
    }

    #[test]
    fn format_one_blobs_are_unchanged_for_older_readers() {
        // Older builds accept only version byte 1 with the caller's AAD as is.
        let key = crate::GroupKey::from_bytes([3; 32]);
        let blob = crate::encrypt_payload(&key, b"hello", b"aad");
        assert_eq!(blob[0], 1);
        assert_eq!(crate::decrypt_payload(&key, &blob, b"aad").unwrap(), b"hello");
    }

    #[test]
    fn flipping_the_version_byte_is_rejected() {
        let key = crate::GroupKey::from_bytes([3; 32]);
        let mut blob = crate::encrypt_payload_compressed(&key, &sample_json(), b"a");
        assert_eq!(blob[0], 2);
        blob[0] = 1;
        assert!(crate::decrypt_payload(&key, &blob, b"a").is_err());
        let mut v1 = crate::encrypt_payload(&key, b"hello", b"a");
        v1[0] = 2;
        assert!(crate::decrypt_payload(&key, &v1, b"a").is_err());
        v1[0] = 3;
        assert!(crate::decrypt_payload(&key, &v1, b"a").is_err());
    }

    #[test]
    fn decompression_bomb_is_refused_at_the_cap() {
        let key = crate::GroupKey::from_bytes([3; 32]);
        let cap = crate::MAX_DECOMPRESSED_PAYLOAD_BYTES;
        let at_cap = zstd::bulk::compress(&vec![b'a'; cap], 3).unwrap();
        assert!(at_cap.len() < 10_000, "a bomb is tiny on the wire");
        let ok = crate::seal(&key, 2, &at_cap, b"a");
        assert_eq!(crate::decrypt_payload(&key, &ok, b"a").unwrap().len(), cap);
        let over = zstd::bulk::compress(&vec![b'a'; cap + 1], 3).unwrap();
        let bomb = crate::seal(&key, 2, &over, b"a");
        assert!(crate::decrypt_payload(&key, &bomb, b"a").is_err());
        // A bigger one, as a hostile peer would send it.
        let huge = zstd::bulk::compress(&vec![0u8; cap * 4], 3).unwrap();
        assert!(crate::decrypt_payload(&key, &crate::seal(&key, 2, &huge, b"a"), b"a").is_err());
    }

    #[test]
    fn corrupt_compressed_body_is_an_error_not_a_panic() {
        let key = crate::GroupKey::from_bytes([3; 32]);
        // Valid AEAD, body that is not a zstd frame.
        let blob = crate::seal(&key, 2, b"not a zstd frame at all", b"a");
        assert!(crate::decrypt_payload(&key, &blob, b"a").is_err());
        // A truncated frame.
        let frame = zstd::bulk::compress(&sample_json(), 3).unwrap();
        let blob = crate::seal(&key, 2, &frame[..frame.len() / 2], b"a");
        assert!(crate::decrypt_payload(&key, &blob, b"a").is_err());
        // Ciphertext tampering.
        let mut blob = crate::encrypt_payload_compressed(&key, &sample_json(), b"a");
        let last = blob.len() - 1;
        blob[last] ^= 1;
        assert!(crate::decrypt_payload(&key, &blob, b"a").is_err());
    }

    #[test]
    fn entity_tag_matches_the_known_answer_vectors() {
        let key = crate::GroupKey::from_bytes([7; 32]);
        assert_eq!(
            crate::entity_tag(&key, "device-a", "meeting:42"),
            "0MzjDaeQ2jfh4Ssy3uhzMQ=="
        );
        assert_eq!(
            crate::entity_tag(&key, "device-b", "meeting:42"),
            "Qd56Fq7z33m7YIxDx9PL7Q=="
        );
        assert_eq!(
            crate::entity_tag(
                &key,
                "device-a",
                "items:calendar_event:google_calendar:evt-1"
            ),
            "Mk3P7jrG+h980ku2zjCo1g=="
        );
        let other = crate::GroupKey::from_bytes([8; 32]);
        assert_eq!(
            crate::entity_tag(&other, "device-a", "meeting:42"),
            "wRkur9z90F4SWJmbfz2twA=="
        );
    }

    #[test]
    fn entity_tag_separates_devices_and_field_boundaries() {
        let key = crate::GroupKey::from_bytes([7; 32]);
        // #458: one calendar event on two devices must not link on the server.
        assert_ne!(
            crate::entity_tag(&key, "device-a", "x"),
            crate::entity_tag(&key, "device-b", "x")
        );
        // Length prefixes: moving a byte across the field boundary changes the tag.
        assert_ne!(
            crate::entity_tag(&key, "ab", "c"),
            crate::entity_tag(&key, "a", "bc")
        );
    }

    #[test]
    fn slice_tag_is_stable_and_differs_by_kind_class_and_month() {
        use crate::SourceClass::{Google, None as NoClass, Other};
        let key = crate::GroupKey::from_bytes([7; 32]);
        let base = crate::slice_tag(&key, "calendar_event", Google, 300);
        assert_eq!(base, crate::slice_tag(&key, "calendar_event", Google, 300));
        assert_eq!(base.len(), 24);
        assert_ne!(base, crate::slice_tag(&key, "email", Google, 300));
        assert_ne!(base, crate::slice_tag(&key, "calendar_event", Other, 300));
        assert_ne!(
            crate::slice_tag(&key, "capture", NoClass, 300),
            crate::slice_tag(&key, "capture", Other, 300)
        );
        assert_ne!(base, crate::slice_tag(&key, "calendar_event", Google, 301));
        assert_ne!(base, crate::kind_tag(&key, "calendar_event"));
        let other = crate::GroupKey::from_bytes([8; 32]);
        assert_ne!(base, crate::slice_tag(&other, "calendar_event", Google, 300));
    }

    #[test]
    fn slice_tag_matches_the_known_answer_vector() {
        // Locks the wire format: changing the label or input layout breaks this.
        let key = crate::GroupKey::from_bytes([7; 32]);
        assert_eq!(
            crate::slice_tag(&key, "calendar_event", crate::SourceClass::Google, 300),
            "+fMBayBUXoUpFPdwO1HSWQ=="
        );
    }

    #[test]
    fn month_bucket_handles_leap_days() {
        use crate::month_bucket;
        assert_eq!(month_bucket(951_868_799_999), 1); // 2000-02-29T23:59:59.999Z
        assert_eq!(month_bucket(951_868_800_000), 2); // 2000-03-01T00:00:00Z
        assert_eq!(month_bucket(1_709_251_199_999), 289); // 2024-02-29T23:59:59.999Z
        assert_eq!(month_bucket(1_709_251_200_000), 290); // 2024-03-01T00:00:00Z
    }

    #[test]
    fn source_class_follows_the_calendar_rule() {
        use crate::{source_class, SourceClass};
        for s in [None, Some(""), Some("  "), Some("google_calendar"), Some(" google_calendar ")] {
            assert_eq!(source_class("calendar_event", s), SourceClass::Google);
        }
        assert_eq!(source_class("calendar_event", Some("outlook")), SourceClass::Other);
        for s in [None, Some(""), Some("google_calendar"), Some("outlook")] {
            assert_eq!(source_class("capture", s), SourceClass::None);
        }
    }

    #[test]
    fn month_bucket_counts_utc_months_from_2000_and_clamps() {
        use crate::{month_bucket, MAX_MONTH_BUCKET};
        assert_eq!(MAX_MONTH_BUCKET, 359);
        assert_eq!(month_bucket(946_684_800_000), 0); // 2000-01-01T00:00:00Z
        assert_eq!(month_bucket(946_684_799_999), 0); // before 2000
        assert_eq!(month_bucket(-5), 0);
        assert_eq!(month_bucket(i64::MIN), 0);
        assert_eq!(month_bucket(949_363_200_000), 1); // 2000-02-01T00:00:00Z
        assert_eq!(month_bucket(949_363_199_999), 0); // 1ms before
        assert_eq!(month_bucket(1_764_547_200_000), 311); // 2025-12-01T00:00:00Z
        assert_eq!(month_bucket(1_767_225_599_999), 311); // 2025-12-31T23:59:59.999Z
        assert_eq!(month_bucket(1_767_225_600_000), 312); // 2026-01-01
        assert_eq!(month_bucket(1_798_761_600_000), 324); // 2027-01-01
        assert_eq!(month_bucket(1_893_456_000_000), 359); // 2030-01-01
        assert_eq!(month_bucket(1_893_455_999_999), 359); // 2029-12-31T23:59:59.999Z
        assert_eq!(month_bucket(4_102_444_800_000), 359);
        assert_eq!(month_bucket(i64::MAX), 359);
    }

    #[test]
    fn kind_tag_is_stable_for_a_group_and_kind() {
        let key = crate::GroupKey::from_bytes([7; 32]);
        assert_eq!(
            crate::kind_tag(&key, "calendar_event"),
            crate::kind_tag(&key, "calendar_event")
        );
        assert_eq!(crate::kind_tag(&key, "calendar_event").len(), 24);
    }

    #[test]
    fn kind_tag_differs_across_kinds_and_groups() {
        let key = crate::GroupKey::from_bytes([7; 32]);
        let other = crate::GroupKey::from_bytes([8; 32]);
        assert_ne!(
            crate::kind_tag(&key, "calendar_event"),
            crate::kind_tag(&key, "email")
        );
        assert_ne!(
            crate::kind_tag(&key, "calendar_event"),
            crate::kind_tag(&other, "calendar_event")
        );
    }

    #[test]
    fn kind_tag_does_not_contain_the_kind() {
        let key = crate::GroupKey::from_bytes([7; 32]);
        let tag = crate::kind_tag(&key, "calendar_event");
        assert!(!tag.contains("calendar_event"));
        // A different HKDF label from entity_tag, so the tags never coincide.
        assert_ne!(tag, crate::entity_tag(&key, "", "calendar_event"));
    }

    #[test]
    fn device_keypair_round_trips_through_bytes() {
        let original = crate::DeviceKeypair::generate();
        let original_public = original.public_key_bytes();
        let original_private = original.to_secret_bytes();

        let restored = crate::DeviceKeypair::from_bytes(original_private);

        assert_eq!(restored.public_key_bytes(), original_public);
        assert_eq!(restored.to_secret_bytes(), original_private);
    }

    #[test]
    fn two_generated_keypairs_are_different() {
        let a = crate::DeviceKeypair::generate();
        let b = crate::DeviceKeypair::generate();
        assert_ne!(a.public_key_bytes(), b.public_key_bytes());
    }

    #[test]
    fn group_key_round_trips_through_bytes() {
        let original = crate::GroupKey::generate();
        let original_bytes = original.to_bytes();

        let restored = crate::GroupKey::from_bytes(original_bytes);

        assert_eq!(restored.to_bytes(), original_bytes);
    }

    #[test]
    fn two_generated_group_keys_are_different() {
        let a = crate::GroupKey::generate();
        let b = crate::GroupKey::generate();
        assert_ne!(a.to_bytes(), b.to_bytes());
    }

    #[test]
    fn round_trips_group_key_through_wrap_unwrap() {
        let sender = crate::DeviceKeypair::generate();
        let recipient = crate::DeviceKeypair::generate();
        let group_key = crate::GroupKey::generate();
        let original_bytes = group_key.to_bytes();

        let wrapped =
            crate::wrap_group_key(&sender, &recipient.public_key_bytes(), &group_key).unwrap();
        let unwrapped =
            crate::unwrap_group_key(&recipient, &sender.public_key_bytes(), &wrapped).unwrap();

        assert_eq!(unwrapped.to_bytes(), original_bytes);
    }

    #[test]
    fn wrong_recipient_cannot_unwrap() {
        let sender = crate::DeviceKeypair::generate();
        let recipient = crate::DeviceKeypair::generate();
        let wrong_device = crate::DeviceKeypair::generate();
        let group_key = crate::GroupKey::generate();

        let wrapped =
            crate::wrap_group_key(&sender, &recipient.public_key_bytes(), &group_key).unwrap();
        let result = crate::unwrap_group_key(&wrong_device, &sender.public_key_bytes(), &wrapped);

        assert!(result.is_err());
    }

    #[test]
    fn wrong_claimed_sender_cannot_unwrap() {
        let sender = crate::DeviceKeypair::generate();
        let impostor = crate::DeviceKeypair::generate();
        let recipient = crate::DeviceKeypair::generate();
        let group_key = crate::GroupKey::generate();

        let wrapped =
            crate::wrap_group_key(&sender, &recipient.public_key_bytes(), &group_key).unwrap();
        let result = crate::unwrap_group_key(&recipient, &impostor.public_key_bytes(), &wrapped);

        assert!(result.is_err());
    }

    #[test]
    fn wrap_group_key_rejects_low_order_recipient_public_key() {
        let sender = crate::DeviceKeypair::generate();
        let group_key = crate::GroupKey::generate();
        let low_order_public_key = [0u8; 32];

        let result = crate::wrap_group_key(&sender, &low_order_public_key, &group_key);

        assert!(result.is_err());
    }

    #[test]
    fn tampered_wrapped_ciphertext_fails_to_unwrap() {
        let sender = crate::DeviceKeypair::generate();
        let recipient = crate::DeviceKeypair::generate();
        let group_key = crate::GroupKey::generate();

        let mut wrapped =
            crate::wrap_group_key(&sender, &recipient.public_key_bytes(), &group_key).unwrap();
        let last = wrapped.ciphertext.len() - 1;
        wrapped.ciphertext[last] ^= 0xFF;

        let result = crate::unwrap_group_key(&recipient, &sender.public_key_bytes(), &wrapped);
        assert!(result.is_err());
    }

    #[test]
    fn tampered_wrapped_nonce_fails_to_unwrap() {
        let sender = crate::DeviceKeypair::generate();
        let recipient = crate::DeviceKeypair::generate();
        let group_key = crate::GroupKey::generate();

        let mut wrapped =
            crate::wrap_group_key(&sender, &recipient.public_key_bytes(), &group_key).unwrap();
        wrapped.nonce[0] ^= 0xFF;

        let result = crate::unwrap_group_key(&recipient, &sender.public_key_bytes(), &wrapped);
        assert!(result.is_err());
    }

    #[test]
    fn round_trips_payload_through_encrypt_decrypt() {
        let group_key = crate::GroupKey::generate();
        let plaintext = b"hello from a meeting transcript";

        let ciphertext = crate::encrypt_payload(&group_key, plaintext, b"meeting-1");
        let decrypted = crate::decrypt_payload(&group_key, &ciphertext, b"meeting-1").unwrap();

        assert_eq!(decrypted, plaintext);
    }

    #[test]
    fn tampered_ciphertext_fails_to_decrypt() {
        let group_key = crate::GroupKey::generate();
        let plaintext = b"hello from a meeting transcript";

        let mut ciphertext = crate::encrypt_payload(&group_key, plaintext, b"");
        let last = ciphertext.len() - 1;
        ciphertext[last] ^= 0xFF;

        let result = crate::decrypt_payload(&group_key, &ciphertext, b"");
        assert!(result.is_err());
    }

    #[test]
    fn wrong_group_key_fails_to_decrypt() {
        let group_key = crate::GroupKey::generate();
        let other_key = crate::GroupKey::generate();
        let plaintext = b"hello from a meeting transcript";

        let ciphertext = crate::encrypt_payload(&group_key, plaintext, b"");
        let result = crate::decrypt_payload(&other_key, &ciphertext, b"");

        assert!(result.is_err());
    }

    #[test]
    fn truncated_ciphertext_fails_to_decrypt_instead_of_panicking() {
        let group_key = crate::GroupKey::generate();
        let too_short = vec![0u8; 5];

        let result = crate::decrypt_payload(&group_key, &too_short, b"");
        assert!(result.is_err());
    }

    #[test]
    fn decrypt_payload_fails_with_wrong_aad() {
        let group_key = crate::GroupKey::generate();
        let plaintext = b"hello from a meeting transcript";

        let ciphertext = crate::encrypt_payload(&group_key, plaintext, b"meeting-1");
        let result = crate::decrypt_payload(&group_key, &ciphertext, b"meeting-2");

        assert!(result.is_err());
    }

    #[test]
    fn decrypt_payload_fails_with_unknown_version_byte() {
        let group_key = crate::GroupKey::generate();
        let plaintext = b"hello from a meeting transcript";

        let mut ciphertext = crate::encrypt_payload(&group_key, plaintext, b"");
        ciphertext[0] = 99;

        let result = crate::decrypt_payload(&group_key, &ciphertext, b"");
        assert!(result.is_err());
    }

    #[test]
    fn encrypt_payload_uses_a_fresh_nonce_each_call() {
        let group_key = crate::GroupKey::generate();
        let plaintext = b"same plaintext both times";

        let first = crate::encrypt_payload(&group_key, plaintext, b"");
        let second = crate::encrypt_payload(&group_key, plaintext, b"");

        assert_ne!(first, second);
        assert_ne!(first[1..13], second[1..13]);
    }
}
