//! One error type for the whole engine. Messages never carry key bytes or row contents.

use std::fmt;

#[derive(Debug)]
pub enum BackupError {
    Io(std::io::Error),
    Db(rusqlite::Error),
    /// Authentication failed, a chunk id did not match its contents, or a key is wrong. Nothing is
    /// said about which, so a caller cannot be used as an oracle.
    Tampered(&'static str),
    /// Not a backup this build understands (bad magic, truncated, malformed manifest).
    Format(String),
    /// The backup was made by a newer format version or app version.
    NewerThanThisApp {
        what: &'static str,
        theirs: String,
        ours: String,
    },
    /// A chunk the manifest lists is not in the source.
    MissingChunk(String),
    /// The library failed `PRAGMA quick_check`; no snapshot was taken.
    SourceCorrupt(String),
    /// A snapshot cannot be loaded into this build's schema (a required column has no value).
    Incompatible(String),
    /// A size or count in the backup is beyond what the engine accepts.
    TooLarge(&'static str),
    /// The restored library failed its checks, and was removed.
    RestoredLibraryInvalid(String),
    WrongPassphrase,
    Cancelled,
    Invalid(String),
    /// The hosted backup server said no (or could not be reached).
    Server(crate::http::ServerError),
}

impl fmt::Display for BackupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BackupError::Io(e) => write!(f, "file error: {e}"),
            BackupError::Db(e) => write!(f, "database error: {e}"),
            BackupError::Tampered(w) => {
                write!(f, "the backup is damaged or the key is wrong ({w})")
            }
            BackupError::Format(m) => write!(f, "not a usable backup: {m}"),
            BackupError::NewerThanThisApp { what, theirs, ours } => {
                write!(
                    f,
                    "this backup needs a newer Whimbrel ({what} {theirs}, this app has {ours})"
                )
            }
            BackupError::MissingChunk(id) => {
                write!(f, "the backup is incomplete: missing piece {id}")
            }
            BackupError::SourceCorrupt(m) => {
                write!(f, "the library has an error, no backup was taken: {m}")
            }
            BackupError::Incompatible(m) => write!(f, "the backup does not fit this version: {m}"),
            BackupError::TooLarge(w) => write!(f, "the backup is larger than allowed ({w})"),
            BackupError::RestoredLibraryInvalid(m) => {
                write!(f, "the restored library failed its checks: {m}")
            }
            BackupError::WrongPassphrase => write!(f, "that passphrase is not right"),
            BackupError::Cancelled => write!(f, "cancelled"),
            BackupError::Invalid(m) => write!(f, "invalid request: {m}"),
            BackupError::Server(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for BackupError {}

impl From<std::io::Error> for BackupError {
    fn from(e: std::io::Error) -> Self {
        BackupError::Io(e)
    }
}
impl From<rusqlite::Error> for BackupError {
    fn from(e: rusqlite::Error) -> Self {
        BackupError::Db(e)
    }
}
impl From<memory::KeyedOpenError> for BackupError {
    fn from(e: memory::KeyedOpenError) -> Self {
        BackupError::Db(e.into())
    }
}

pub type Result<T> = std::result::Result<T, BackupError>;
