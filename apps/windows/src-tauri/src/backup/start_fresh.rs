//! "Start fresh with this library" (backups phase 3, c6): the order of its steps, the Mac's `runStartFresh`. The server
//! goes first (nothing changes here if it refuses), then this library is made ready to send, then the new sync copy is
//! recorded, and only then does the restored library become the kept one, because that is what lets sync rounds run.

use std::sync::Arc;

use backup::http::{BackupClient, ServerError, StartedFresh};
use schemars::JsonSchema;
use serde::Serialize;

use crate::syncing::controller::SyncController;

/// Why Start fresh did not finish, for the banner's words. Finishing has no value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Problem {
    /// This computer did not join by recovery key in the last 30 days.
    NotAvailable,
    /// Another computer is starting fresh right now.
    Busy,
    /// The server said no or could not be reached.
    NothingChanged,
    /// The sync copy was replaced, but this computer could not get ready to send its library. A retry with the same
    /// request id gets the same copy back.
    Unfinished,
}

/// The steps, so a test can script them.
pub trait Steps {
    /// One id per attempt, kept until it succeeds, so a retry after a lost reply gets the same database back.
    fn request_id(&self) -> Option<String>;
    fn forget_request_id(&self);
    /// The server call. `Ok` is the new database and a token for it (never logged).
    fn server(&self, request_id: &str) -> Result<StartedFresh, ServerError>;
    /// Queues this library to go up to the new copy.
    fn prepare_library(&self) -> bool;
    /// Points sync at the new database and records it as the one this library is ready for. This computer may already
    /// be signed in to the old copy, whose token no longer works.
    fn adopt(&self, database: &StartedFresh) -> bool;
    /// The same as "Keep this library": sync may start and the way back closes.
    fn keep(&self) -> bool;
}

pub fn run(steps: &dyn Steps) -> Result<(), Problem> {
    let Some(id) = steps.request_id() else { return Err(Problem::NothingChanged) };
    let database = steps.server(&id).map_err(|e| {
        let (problem, stale_id) = refusal(&e);
        if stale_id {
            steps.forget_request_id();
        }
        tracing::warn!(error = %e, "start fresh: the server did not replace the sync copy");
        problem
    })?;
    if !(steps.prepare_library() && steps.adopt(&database) && steps.keep()) {
        return Err(Problem::Unfinished);
    }
    steps.forget_request_id();
    Ok(())
}

/// The words for a server answer, and whether the request id must not be sent again: a superseded id belongs to a
/// database that has since been replaced, so sending it again could only fail.
fn refusal(e: &ServerError) -> (Problem, bool) {
    match (e.user_code(), e) {
        ("start_fresh_not_available", _) => (Problem::NotAvailable, false),
        ("reset_in_progress", _) => (Problem::Busy, false),
        ("start_fresh_superseded", _) => (Problem::NothingChanged, true),
        // An id the server will not take would be refused every time.
        (_, ServerError::Other { code, .. }) if code == "invalid_request_id" => (Problem::NothingChanged, true),
        _ => (Problem::NothingChanged, false),
    }
}

/// The server step over the real client, signed in as this computer.
pub fn server_call(sync: &Arc<SyncController>, request_id: &str) -> Result<StartedFresh, ServerError> {
    let base = sync.backup_base_url().map_err(|_| ServerError::Unauthorized)?;
    let client = BackupClient::new(&base, Box::new(super::live::SyncAuth(sync.clone())));
    client.start_fresh(request_id)
}

#[cfg(test)]
#[path = "start_fresh_tests.rs"]
mod tests;
