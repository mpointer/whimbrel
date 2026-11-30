//! The local "back up to a file" (Free) and "restore from a file": the same engine, a file container in
//! place of R2. One finished file is one snapshot.
//!
//! Layout: `WHIMBKUP` magic, a length-prefixed JSON header (key mode, account id, and for a passphrase
//! file the passphrase-sealed random root key), then frames: `1` chunk (32-byte id, u32 length, sealed
//! bytes), `2` manifest (u32 length, sealed manifest), `3` end marker. The file is written under a
//! `.partial` name and renamed once finished, so an interrupted backup never leaves a file that looks
//! complete, and a file without its manifest frame is refused.

use std::collections::{HashMap, HashSet};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use rand::RngCore;
use sync::GroupKey;
use zeroize::Zeroizing;

use crate::crypto::MAX_SEALED_BYTES;
use crate::error::{BackupError, Result};
use crate::keys::BackupKeys;
use crate::manifest::Manifest;
use crate::restore::{open_snapshot, restore_snapshot, RestoreOutcome, RestoreRequest};
use crate::snapshot::{create_snapshot, Hooks, SnapshotOutcome, SnapshotRequest};
use crate::store::{ChunkSink, ChunkSource};

const MAGIC: &[u8; 8] = b"WHIMBKUP";
const MAX_HEADER: usize = 64 * 1024;
const F_CHUNK: u8 = 1;
const F_MANIFEST: u8 = 2;
const F_END: u8 = 3;

/// How a backup file is locked.
#[derive(Clone, Copy)]
pub enum FileProtection<'a> {
    /// Under keys derived from the account's group key. Opens on any computer that has the group key.
    GroupKey {
        group_key: &'a GroupKey,
        account_id: &'a str,
    },
    /// Under a random key that is sealed inside the file with this passphrase (at least 12 characters;
    /// the same sealed format as the library recovery file). For a person with no group key.
    Passphrase(&'a str),
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Header {
    v: u32,
    mode: String,
    account_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sealed_root: Option<String>,
}

fn partial_path(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".partial");
    PathBuf::from(s)
}

struct FileSink {
    w: BufWriter<std::fs::File>,
    seen: HashSet<String>,
}

impl ChunkSink for FileSink {
    fn has_chunk(&mut self, id: &str) -> Result<bool> {
        Ok(self.seen.contains(id))
    }
    fn put_chunk(&mut self, id: &str, sealed: &[u8]) -> Result<()> {
        if !self.seen.insert(id.to_string()) {
            return Ok(());
        }
        let raw = hex::decode(id).map_err(|_| BackupError::Format("chunk id".into()))?;
        self.w.write_all(&[F_CHUNK])?;
        self.w.write_all(&raw)?;
        self.w.write_all(
            &u32::try_from(sealed.len())
                .map_err(|_| BackupError::TooLarge("chunk"))?
                .to_le_bytes(),
        )?;
        self.w.write_all(sealed)?;
        Ok(())
    }
}

/// Backs the library up into one file at `out` (which must not exist). The partial file is removed on
/// any error.
pub fn backup_to_file(
    req: &SnapshotRequest<'_>,
    out: &Path,
    protection: FileProtection<'_>,
    hooks: &mut Hooks<'_>,
) -> Result<SnapshotOutcome> {
    if out.exists() {
        return Err(BackupError::Invalid(
            "the backup file already exists".into(),
        ));
    }
    let (keys, header) = match protection {
        FileProtection::GroupKey {
            group_key,
            account_id,
        } => (
            BackupKeys::from_group_key(group_key),
            Header {
                v: 1,
                mode: "group".into(),
                account_id: account_id.to_string(),
                sealed_root: None,
            },
        ),
        FileProtection::Passphrase(pass) => {
            let mut root = Zeroizing::new([0u8; 32]);
            rand::rngs::OsRng.fill_bytes(&mut *root);
            let sealed =
                sealed::recovery::make_recovery_file(&root, pass).map_err(|e| match e {
                    sealed::recovery::RecoveryError::PassphraseTooShort => {
                        BackupError::Invalid(format!(
                            "the passphrase needs at least {} characters",
                            sealed::recovery::MIN_PASSPHRASE_CHARS
                        ))
                    }
                    _ => BackupError::Invalid("could not seal the key".into()),
                })?;
            (
                BackupKeys::from_root(&root),
                Header {
                    v: 1,
                    mode: "passphrase".into(),
                    account_id: String::new(),
                    sealed_root: Some(sealed),
                },
            )
        }
    };
    let req = SnapshotRequest {
        account_id: &header.account_id,
        ..*req
    };
    let partial = partial_path(out);
    let result = (|| -> Result<SnapshotOutcome> {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&partial)?;
        let mut w = BufWriter::new(file);
        let hj = serde_json::to_vec(&header).expect("header serializes");
        w.write_all(MAGIC)?;
        w.write_all(&u32::try_from(hj.len()).expect("small").to_le_bytes())?;
        w.write_all(&hj)?;
        let mut sink = FileSink {
            w,
            seen: HashSet::new(),
        };
        let outcome = create_snapshot(&req, &keys, &mut sink, hooks)?;
        let mut w = sink.w;
        w.write_all(&[F_MANIFEST])?;
        w.write_all(
            &u32::try_from(outcome.sealed_manifest.len())
                .map_err(|_| BackupError::TooLarge("manifest"))?
                .to_le_bytes(),
        )?;
        w.write_all(&outcome.sealed_manifest)?;
        w.write_all(&[F_END])?;
        w.flush()?;
        let file = w
            .into_inner()
            .map_err(|e| BackupError::Io(e.into_error()))?;
        file.sync_all()?;
        Ok(outcome)
    })();
    match result {
        Ok(o) => {
            if let Err(e) = std::fs::rename(&partial, out) {
                let _ = std::fs::remove_file(&partial);
                return Err(e.into());
            }
            Ok(o)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&partial);
            Err(e)
        }
    }
}

pub struct FileSource {
    file: std::fs::File,
    index: HashMap<String, (u64, u32)>,
    manifest: (u64, u32),
}

impl ChunkSource for FileSource {
    fn get_chunk(&mut self, id: &str) -> Result<Vec<u8>> {
        let (off, len) = *self
            .index
            .get(id)
            .ok_or_else(|| BackupError::MissingChunk(id.to_string()))?;
        self.file.seek(SeekFrom::Start(off))?;
        let mut buf = vec![0u8; len as usize];
        self.file.read_exact(&mut buf)?;
        Ok(buf)
    }
}

fn read_exact_or_format<R: Read>(r: &mut R, buf: &mut [u8]) -> Result<()> {
    r.read_exact(buf).map_err(|e| {
        if e.kind() == std::io::ErrorKind::UnexpectedEof {
            BackupError::Format("the file ends early; it is not a finished backup".into())
        } else {
            BackupError::Io(e)
        }
    })
}

/// An opened backup file: the keys, the manifest, and the chunks.
pub struct OpenedFile {
    pub manifest: Manifest,
    pub source: FileSource,
    pub keys: BackupKeys,
    pub account_id: String,
    sealed_manifest_len: u32,
}

impl OpenedFile {
    pub fn sealed_manifest_len(&self) -> u32 {
        self.sealed_manifest_len
    }
}

pub fn open_backup_file(
    path: &Path,
    protection: FileProtection<'_>,
    app_version: &str,
) -> Result<OpenedFile> {
    let mut file = std::fs::File::open(path)?;
    let file_len = file.metadata()?.len();
    let mut magic = [0u8; 8];
    read_exact_or_format(&mut file, &mut magic)?;
    if &magic != MAGIC {
        return Err(BackupError::Format(
            "this is not a Whimbrel backup file".into(),
        ));
    }
    let mut n = [0u8; 4];
    read_exact_or_format(&mut file, &mut n)?;
    let hlen = u32::from_le_bytes(n) as usize;
    if hlen > MAX_HEADER {
        return Err(BackupError::Format("header".into()));
    }
    let mut hj = vec![0u8; hlen];
    read_exact_or_format(&mut file, &mut hj)?;
    let header: Header =
        serde_json::from_slice(&hj).map_err(|_| BackupError::Format("header".into()))?;
    if header.v != 1 {
        return Err(BackupError::NewerThanThisApp {
            what: "backup file",
            theirs: header.v.to_string(),
            ours: "1".into(),
        });
    }
    let keys = match (header.mode.as_str(), protection) {
        ("group", FileProtection::GroupKey { group_key, .. }) => {
            BackupKeys::from_group_key(group_key)
        }
        ("passphrase", FileProtection::Passphrase(pass)) => {
            let sealed = header
                .sealed_root
                .as_deref()
                .ok_or_else(|| BackupError::Format("header".into()))?;
            let root = Zeroizing::new(
                sealed::recovery::open_recovery_file(sealed, pass)
                    .map_err(|_| BackupError::WrongPassphrase)?,
            );
            BackupKeys::from_root(&root)
        }
        ("group", _) => {
            return Err(BackupError::Invalid(
                "this backup is locked with your sync key, not a passphrase".into(),
            ))
        }
        ("passphrase", _) => {
            return Err(BackupError::Invalid(
                "this backup is locked with a passphrase".into(),
            ))
        }
        _ => return Err(BackupError::Format("header".into())),
    };
    // Scan the frames (headers only; chunk bodies are skipped).
    let mut index: HashMap<String, (u64, u32)> = HashMap::new();
    let mut manifest: Option<(u64, u32)> = None;
    let mut ended = false;
    let mut pos = 8 + 4 + hlen as u64;
    while pos < file_len {
        file.seek(SeekFrom::Start(pos))?;
        let mut kind = [0u8; 1];
        read_exact_or_format(&mut file, &mut kind)?;
        pos += 1;
        match kind[0] {
            F_CHUNK => {
                let mut id = [0u8; 32];
                read_exact_or_format(&mut file, &mut id)?;
                read_exact_or_format(&mut file, &mut n)?;
                let len = u32::from_le_bytes(n);
                pos += 36;
                if len as usize > MAX_SEALED_BYTES || pos + u64::from(len) > file_len {
                    return Err(BackupError::Format(
                        "a piece runs past the end of the file".into(),
                    ));
                }
                index.insert(hex::encode(id), (pos, len));
                pos += u64::from(len);
            }
            F_MANIFEST => {
                read_exact_or_format(&mut file, &mut n)?;
                let len = u32::from_le_bytes(n);
                pos += 4;
                if len as usize > MAX_SEALED_BYTES || pos + u64::from(len) > file_len {
                    return Err(BackupError::Format("manifest".into()));
                }
                manifest = Some((pos, len));
                pos += u64::from(len);
            }
            F_END => {
                ended = true;
                break;
            }
            _ => return Err(BackupError::Format("unknown frame".into())),
        }
    }
    let (moff, mlen) = match (manifest, ended) {
        (Some(m), true) => m,
        _ => {
            return Err(BackupError::Format(
                "the file is not a finished backup".into(),
            ))
        }
    };
    file.seek(SeekFrom::Start(moff))?;
    let mut sealed = vec![0u8; mlen as usize];
    read_exact_or_format(&mut file, &mut sealed)?;
    let manifest = open_snapshot(&keys, &header.account_id, &sealed, app_version)?;
    Ok(OpenedFile {
        manifest,
        source: FileSource {
            file,
            index,
            manifest: (moff, mlen),
        },
        keys,
        account_id: header.account_id,
        sealed_manifest_len: mlen,
    })
}

/// Restores a backup file into a new library (see `restore_snapshot`).
pub fn restore_from_file(
    path: &Path,
    protection: FileProtection<'_>,
    req_base: &RestoreRequest<'_>,
    hooks: &mut Hooks<'_>,
) -> Result<(Manifest, RestoreOutcome)> {
    let mut opened = open_backup_file(path, protection, req_base.app_version)?;
    let req = RestoreRequest {
        account_id: &opened.account_id.clone(),
        ..*req_base
    };
    let outcome = restore_snapshot(
        &req,
        &opened.keys,
        &opened.manifest,
        &mut opened.source,
        hooks,
    )?;
    let _ = opened.source.manifest;
    Ok((opened.manifest, outcome))
}
