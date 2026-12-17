/// Unified error types for the openkb crate.
///
/// Uses `thiserror` for ergonomic error definitions with automatic
/// `Display` and `From` implementations.
use thiserror::Error;

/// All errors that can occur within openkb.
#[derive(Error, Debug)]
pub enum OpenkbError {
    /// SQLite / rusqlite failures.
    #[error("Database error: {0}")]
    Database(#[from] rusqlite::Error),

    /// Filesystem I/O failures.
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    /// HTTP request failures.
    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),

    /// JSON serialization / deserialization failures.
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    /// YAML parsing failures.
    #[error("YAML error: {0}")]
    Yaml(String),

    /// Tokenizer failures.
    #[error("Tokenizer error: {0}")]
    Tokenizer(String),

    /// Embedding generation failures.
    #[error("Embedding error: {0}")]
    Embedding(String),

    /// Memory block operation failures.
    #[error("Memory block error: {0}")]
    MemoryBlock(String),

    /// Configuration loading failures.
    #[error("Config error: {0}")]
    Config(String),

    /// Indexing failures.
    #[error("Index error: {0}")]
    Index(String),

    /// Attempted write on a read-only block.
    #[error("Block is read-only: {0}")]
    ReadOnly(String),

    /// Requested resource not found.
    #[error("Block not found: {0}")]
    NotFound(String),
}

/// Crate-wide `Result` alias.
pub type Result<T> = std::result::Result<T, OpenkbError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn database_error_displays_message() {
        let err = OpenkbError::Database(rusqlite::Error::InvalidQuery);
        let msg = format!("{err}");
        assert!(msg.contains("Database error"), "got: {msg}");
    }

    #[test]
    fn io_error_displays_message() {
        let io_err = std::io::Error::new(std::io::ErrorKind::NotFound, "file missing");
        let err = OpenkbError::Io(io_err);
        let msg = format!("{err}");
        assert!(msg.contains("IO error"), "got: {msg}");
        assert!(msg.contains("file missing"), "got: {msg}");
    }

    #[test]
    fn yaml_error_displays_message() {
        let err = OpenkbError::Yaml("bad indent".into());
        assert_eq!(format!("{err}"), "YAML error: bad indent");
    }

    #[test]
    fn not_found_error_displays_message() {
        let err = OpenkbError::NotFound("block_42".into());
        assert_eq!(format!("{err}"), "Block not found: block_42");
    }

    #[test]
    fn read_only_error_displays_message() {
        let err = OpenkbError::ReadOnly("system_block".into());
        assert_eq!(format!("{err}"), "Block is read-only: system_block");
    }

    #[test]
    fn result_alias_works_with_ok() {
        fn make_ok() -> Result<i32> {
            Ok(42)
        }
        let r = make_ok();
        assert_eq!(r.unwrap(), 42);
    }

    #[test]
    fn result_alias_works_with_err() {
        let r: Result<i32> = Err(OpenkbError::Config("missing key".into()));
        assert!(r.is_err());
    }

    #[test]
    fn from_io_error_converts() {
        let io_err = std::io::Error::other("disk full");
        let err: OpenkbError = io_err.into();
        assert!(matches!(err, OpenkbError::Io(_)));
    }

    #[test]
    fn from_json_error_converts() {
        let json_err = serde_json::from_str::<String>("not json").unwrap_err();
        let err: OpenkbError = json_err.into();
        assert!(matches!(err, OpenkbError::Json(_)));
    }
}
