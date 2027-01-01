use thiserror::Error;

pub type Result<T> = std::result::Result<T, CoreError>;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("unsupported catalog schema version: {found} (supported: {supported})")]
    UnsupportedSchemaVersion { found: u32, supported: u32 },

    #[error("invalid catalog data: {0}")]
    InvalidCatalog(String),

    #[error("disallowed download URL: {0}")]
    InvalidDownloadUrl(String),

    #[error("checksum mismatch for {asset}: expected {expected}, got {actual}")]
    ChecksumMismatch {
        asset: String,
        expected: String,
        actual: String,
    },

    #[error("source disc verification failed: {0}")]
    SourceDiscMismatch(String),

    #[error("unsafe archive entry path rejected: {0}")]
    ArchiveTraversal(String),

    #[error("unsupported archive format: {0}")]
    UnsupportedArchive(String),

    #[error("archive error: {0}")]
    Archive(String),

    #[error("patch error: {0}")]
    Patch(String),

    #[error("external patcher failed (exit {exit_code:?}): {message}")]
    ExternalPatcherFailed {
        exit_code: Option<i32>,
        message: String,
    },

    #[error("switch target error: {0}")]
    SwitchTarget(String),

    #[error("preflight check failed: {0}")]
    PreflightFailed(String),

    #[error("unsupported host platform: {0}")]
    UnsupportedHost(String),

    #[error("network request failed: {0}")]
    Network(#[from] reqwest::Error),

    #[error("HTTP error {status} for {url}")]
    HttpStatus { status: u16, url: String },

    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),

    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("not found: {0}")]
    NotFound(String),

    #[error("LAN sync error: {0}")]
    Sync(String),
}
