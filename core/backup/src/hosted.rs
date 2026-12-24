//! Hosted backups: the upload and restore drivers over [`crate::http::BackupClient`] (spec section 19.1).
//!
//! Upload: `begin`, snapshot into an [`HttpSink`], the sealed manifest, `commit`, a spot check of 5 random
//! chunks (download, decrypt, hash), `verify`. Only after `verify` is a snapshot "backed up".
//! Restore: list snapshots, a restore session, the manifest, [`HttpSource`] for the chunks, and the
//! recovery enrolment for a computer with no other device.

use std::collections::HashSet;
use std::path::Path;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use memory::DbKey;
use rand::seq::SliceRandom;

use crate::crypto::open_chunk;
use crate::error::{BackupError, Result};
use crate::http::{BackupClient, BeginRequest, Kind, Mode, ServerError, Session};
use crate::keys::BackupKeys;
use crate::manifest::Manifest;
use crate::proof;
use crate::recovery::RecoveryKey;
use crate::restore::open_snapshot;
use crate::snapshot::{create_snapshot, Hooks, SnapshotRequest};
use crate::store::{ChunkSink, ChunkSource};

/// Chunks the sink holds before it asks the server what is missing and sends it (one `missing` call
/// lists the account's chunks, so asking once per chunk would be hundreds of listings).
const BATCH_CHUNKS: usize = 32;
const BATCH_BYTES: usize = 48 * 1024 * 1024;
/// Chunks opened and hashed after commit (spec section 12).
pub const SPOT_CHECK_CHUNKS: usize = 5;

impl From<ServerError> for BackupError {
    fn from(e: ServerError) -> Self {
        BackupError::Server(e)
    }
}

/// A [`ChunkSink`] that uploads through a session. `has_chunk` always answers "no" so the engine seals
/// every chunk; the sink then asks `missing` for a batch at a time and sends only those. Call
/// [`HttpSink::finish`] after the snapshot and before the manifest.
pub struct HttpSink<'a> {
    client: &'a BackupClient,
    session: &'a Session,
    pending: Vec<(String, Vec<u8>)>,
    pending_bytes: usize,
    pub chunks_seen: usize,
    pub chunks_uploaded: usize,
    pub bytes_uploaded: u64,
}

impl<'a> HttpSink<'a> {
    pub fn new(client: &'a BackupClient, session: &'a Session) -> Self {
        HttpSink {
            client,
            session,
            pending: Vec::new(),
            pending_bytes: 0,
            chunks_seen: 0,
            chunks_uploaded: 0,
            bytes_uploaded: 0,
        }
    }

    fn flush(&mut self) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let ids: Vec<String> = self.pending.iter().map(|(id, _)| id.clone()).collect();
        let missing: HashSet<String> = self
            .client
            .missing(self.session, &ids)?
            .into_iter()
            .collect();
        let mut sent: HashSet<String> = HashSet::new();
        for (id, sealed) in std::mem::take(&mut self.pending) {
            if missing.contains(&id) && sent.insert(id.clone()) {
                self.client.put_chunk(self.session, &id, &sealed)?;
                self.chunks_uploaded += 1;
                self.bytes_uploaded += sealed.len() as u64;
            }
        }
        self.pending_bytes = 0;
        Ok(())
    }

    pub fn finish(&mut self) -> Result<()> {
        self.flush()
    }
}

impl ChunkSink for HttpSink<'_> {
    fn has_chunk(&mut self, _id: &str) -> Result<bool> {
        Ok(false)
    }

    fn put_chunk(&mut self, id: &str, sealed: &[u8]) -> Result<()> {
        if sealed.len() as u64 > self.session.max_object_bytes {
            return Err(BackupError::TooLarge(
                "a backup piece is over the server's limit",
            ));
        }
        self.chunks_seen += 1;
        self.pending_bytes += sealed.len();
        self.pending.push((id.to_string(), sealed.to_vec()));
        if self.pending.len() >= BATCH_CHUNKS || self.pending_bytes >= BATCH_BYTES {
            self.flush()?;
        }
        Ok(())
    }
}

/// A [`ChunkSource`] over a restore (or upload) session.
pub struct HttpSource<'a> {
    pub client: &'a BackupClient,
    pub session: &'a Session,
}

impl ChunkSource for HttpSource<'_> {
    fn get_chunk(&mut self, id: &str) -> Result<Vec<u8>> {
        match self.client.get_chunk(self.session, id) {
            Ok(b) => Ok(b),
            Err(ServerError::NotFound) => Err(BackupError::MissingChunk(id.to_string())),
            Err(e) => Err(e.into()),
        }
    }
}

pub struct HostedRequest<'a> {
    pub library: &'a Path,
    pub library_key: Option<&'a DbKey>,
    pub scratch_dir: &'a Path,
    pub device_id: &'a str,
    pub device_name: &'a str,
    pub app_version: &'a str,
    pub created_at_unix_ms: i64,
    pub kind: Kind,
    /// "Back up now".
    pub manual: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunReport {
    pub snapshot_id: String,
    pub rows: u64,
    pub chunks: usize,
    pub chunks_uploaded: usize,
    pub bytes_uploaded: u64,
    pub bytes_stored: u64,
    pub soft_cap_reached: bool,
    pub chunks_checked: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunOutcome {
    /// Committed and spot-checked: this is "backed up".
    Verified(RunReport),
    /// A verified daily snapshot of this computer exists in the last 20 hours. Not a failure.
    AlreadyDone,
    /// Another computer (or server cleanup) holds the upload slot. Not a failure; try again later.
    Busy,
}

fn unique(ids: Vec<&str>) -> Vec<String> {
    let mut seen = HashSet::new();
    ids.into_iter()
        .filter(|i| seen.insert(*i))
        .map(str::to_string)
        .collect()
}

/// Takes one hosted backup. Errors leave nothing visible: a half snapshot has no manifest, and a failed
/// commit or check leaves the session for the next run (the same computer takes its own slot over).
pub fn run_backup(
    client: &BackupClient,
    req: &HostedRequest<'_>,
    keys: &BackupKeys,
    hooks: &mut Hooks<'_>,
) -> Result<RunOutcome> {
    let session = match client.begin(BeginRequest {
        mode: Mode::Upload,
        kind: req.kind,
        manual: req.manual,
    }) {
        Ok(s) => s,
        Err(ServerError::AlreadyDone) => return Ok(RunOutcome::AlreadyDone),
        Err(ServerError::UploadInProgress) => return Ok(RunOutcome::Busy),
        Err(e) => return Err(e.into()),
    };
    let mut sink = HttpSink::new(client, &session);
    let snap_req = SnapshotRequest {
        library: req.library,
        library_key: req.library_key,
        scratch_dir: req.scratch_dir,
        device_id: req.device_id,
        device_name: req.device_name,
        app_version: req.app_version,
        created_at_unix_ms: req.created_at_unix_ms,
        account_id: &session.account_id,
    };
    let outcome = create_snapshot(&snap_req, keys, &mut sink, hooks)?;
    sink.finish()?;
    client.put_manifest(&session, &outcome.sealed_manifest)?;
    let ids = unique(outcome.manifest.chunk_ids());
    let committed = match client.commit(&session, &ids) {
        Err(ServerError::ManifestMissing) => {
            // The manifest object did not land: send it again and ask once more.
            client.put_manifest(&session, &outcome.sealed_manifest)?;
            client.commit(&session, &ids)
        }
        other => other,
    };
    let committed = match committed {
        Ok(c) => c,
        Err(ServerError::AlreadyCommitted) => crate::http::CommitResult {
            snapshot_id: session.snapshot_id.clone(),
            bytes: 0,
            chunks: ids.len() as u64,
            bytes_stored: 0,
            soft_cap_reached: false,
            already_committed: true,
        },
        Err(e) => return Err(e.into()),
    };
    // The spot check: download and open a few chunks. A chunk that does not open or hash is not backed up.
    let mut picks = ids.clone();
    picks.shuffle(&mut rand::thread_rng());
    picks.truncate(SPOT_CHECK_CHUNKS);
    for id in &picks {
        let sealed = match client.get_chunk(&session, id) {
            Ok(b) => b,
            Err(ServerError::NotFound) => return Err(BackupError::MissingChunk(id.clone())),
            Err(e) => return Err(e.into()),
        };
        open_chunk(keys, &session.account_id, id, &sealed)?;
    }
    client.verify(&session)?;
    Ok(RunOutcome::Verified(RunReport {
        snapshot_id: session.snapshot_id.clone(),
        rows: outcome.stats.rows,
        chunks: ids.len(),
        chunks_uploaded: sink.chunks_uploaded,
        bytes_uploaded: sink.bytes_uploaded,
        bytes_stored: committed.bytes_stored,
        soft_cap_reached: committed.soft_cap_reached,
        chunks_checked: picks.len(),
    }))
}

/// Opens a restore session and the manifest of `snapshot_id`. Refuses a manifest from a newer app.
pub fn open_remote_snapshot(
    client: &BackupClient,
    keys: &BackupKeys,
    snapshot_id: &str,
    app_version: &str,
) -> Result<(Session, Manifest)> {
    let session = client.begin(BeginRequest {
        mode: Mode::Restore,
        kind: Kind::Daily,
        manual: false,
    })?;
    let sealed = match client.get_manifest(&session, snapshot_id) {
        Ok(b) => b,
        Err(ServerError::NotFound) => return Err(BackupError::MissingChunk("manifest".into())),
        Err(e) => return Err(e.into()),
    };
    let manifest = open_snapshot(keys, &session.account_id, &sealed, app_version)?;
    Ok((session, manifest))
}

/// What a recovery enrolment gives the new computer.
pub struct Recovered {
    pub group_key: sync::GroupKey,
    pub account_id: String,
    pub turso_token: String,
    pub turso_database_url: String,
    pub recovery_version: i64,
    /// The locked blob exactly as the server holds it, for [`recovery_confirm_enrolled`].
    pub recovery_blob: String,
}

/// Proves possession of the recovery key, enrols this device (the server signs out every earlier one) and
/// opens the group key locally. A wrong key fails at the server's check (and counts toward its limit of 5);
/// the server never sees the key or the group key.
pub fn recover_enrol(
    client: &BackupClient,
    rk: &RecoveryKey,
    device_public_key: &str,
    platform: Option<&str>,
) -> Result<Recovered> {
    let challenge = client.recovery_challenge()?;
    let sig = proof::sign_enroll(
        rk,
        &challenge.account_id,
        &challenge.nonce,
        device_public_key,
    );
    let enrolled = client.recovery_enroll(&challenge.nonce, &proof::b64(&sig), platform)?;
    let blob = STANDARD
        .decode(enrolled.recovery_blob.as_bytes())
        .map_err(|_| BackupError::Tampered("recovery blob"))?;
    let group_key = rk.unwrap_group_key(&blob, &enrolled.account_id)?;
    Ok(Recovered {
        group_key,
        account_id: enrolled.account_id.clone(),
        turso_token: enrolled.turso_token.clone(),
        turso_database_url: enrolled.turso_database_url.clone(),
        recovery_version: enrolled.recovery_version,
        recovery_blob: enrolled.recovery_blob.clone(),
    })
}

/// Confirms the key that just enrolled this computer (issue 1383): the same key and the same blob are stored again
/// with a proof from it, so the server records this computer as the one that saved it and stops asking. The bytes are
/// the server's own, so it is not a replacement and the owner gets no email. Best effort for the caller: the
/// enrolment is already done, and a failure only leaves the server asking.
pub fn recovery_confirm_enrolled(
    client: &BackupClient,
    rk: &RecoveryKey,
    recovery_blob: &str,
    version: i64,
    device_public_key: &str,
) -> Result<()> {
    put_with_proof(client, rk, rk, recovery_blob, device_public_key, version)
}

/// Stores a first recovery key (no proof needed). `version` must be [`crate::recovery::WRAP_VERSION`]: the Worker
/// requires it to equal the blob's first byte (it is the wrap format, not a counter).
pub fn recovery_set_first(
    client: &BackupClient,
    rk: &RecoveryKey,
    group_key: &sync::GroupKey,
    account_id: &str,
    version: i64,
) -> Result<()> {
    let blob = proof::b64(&rk.wrap_group_key(group_key, account_id));
    let verifier = proof::b64(&proof::verifier_public_key(rk));
    client.recovery_put(&crate::http::RecoveryPut {
        blob_b64: &blob,
        verifier_public_key_b64: &verifier,
        version,
        proof: None,
    })?;
    Ok(())
}

/// Replaces the stored key: the CURRENT key signs a challenge naming the new verifier exactly as sent.
pub fn recovery_replace(
    client: &BackupClient,
    current: &RecoveryKey,
    new: &RecoveryKey,
    group_key: &sync::GroupKey,
    account_id: &str,
    device_public_key: &str,
    version: i64,
) -> Result<()> {
    let blob = proof::b64(&new.wrap_group_key(group_key, account_id));
    put_with_proof(client, current, new, &blob, device_public_key, version)
}

/// Stores `blob` under `new`, with a fresh proof from `current`.
fn put_with_proof(
    client: &BackupClient,
    current: &RecoveryKey,
    new: &RecoveryKey,
    blob: &str,
    device_public_key: &str,
    version: i64,
) -> Result<()> {
    let challenge = client.recovery_challenge()?;
    let verifier = proof::b64(&proof::verifier_public_key(new));
    let sig = proof::sign_replace(
        current,
        &challenge.account_id,
        &challenge.nonce,
        device_public_key,
        &verifier,
    );
    client.recovery_put(&crate::http::RecoveryPut {
        blob_b64: blob,
        verifier_public_key_b64: &verifier,
        version,
        proof: Some((&challenge.nonce, &proof::b64(&sig))),
    })?;
    Ok(())
}
