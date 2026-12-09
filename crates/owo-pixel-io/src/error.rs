use core::fmt;

use owo_pixel_core::{CanvasError, CoreError};

/// Fail-closed error type for `owo-pixel-io` binary codecs and filesystem persistence.
#[derive(Debug)]
pub enum IoError {
    /// Core document/buffer invariant violation.
    Core(CoreError),
    /// Underlying OS I/O error.
    Io(std::io::Error),
    /// File or byte slice is too short to contain the header or trailing digest.
    Truncated { context: &'static str },
    /// Magic prefix or format version does not match `OPIX\0\x01`.
    InvalidMagic,
    /// Trailing 32-byte BLAKE3 integrity digest does not match payload bytes.
    DigestMismatch,
    /// Unexpected trailing bytes remained between the final section and the digest.
    TrailingBytes { remaining: usize },
    /// Invalid enum tag, reserved flag bit, or malformed field value.
    InvalidFormat { context: &'static str },
    /// Invalid UTF-8 in layer name, tag name, or metadata key/value.
    InvalidUtf8 { context: &'static str },
    /// Pre-allocation limit or safety budget exceeded before allocating.
    LimitExceeded {
        kind: &'static str,
        limit: usize,
        requested: usize,
    },
    /// LZ4 decompression failed or returned an unexpected byte length.
    DecompressionFailed { context: &'static str },
    /// Path failed confinement validation (`..`, NUL byte, symlink escape, or outside root).
    PathRejected { reason: &'static str },
    /// Export failed format, palette, dimension, or preset invariant validation.
    ExportValidation { reason: &'static str },
}

impl fmt::Display for IoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Core(err) => write!(f, "core error: {err:?}"),
            Self::Io(err) => write!(f, "i/o error: {err}"),
            Self::Truncated { context } => {
                write!(f, "truncated .opix input while reading {context}")
            }
            Self::InvalidMagic => write!(f, "invalid .opix magic or unsupported format version"),
            Self::DigestMismatch => write!(f, ".opix blake3 integrity digest mismatch"),
            Self::TrailingBytes { remaining } => {
                write!(
                    f,
                    "unexpected {remaining} trailing bytes before .opix digest"
                )
            }
            Self::InvalidFormat { context } => write!(f, "invalid .opix format: {context}"),
            Self::InvalidUtf8 { context } => write!(f, "invalid UTF-8 in {context}"),
            Self::LimitExceeded {
                kind,
                limit,
                requested,
            } => write!(
                f,
                "{kind} limit exceeded: requested {requested}, max {limit}"
            ),
            Self::DecompressionFailed { context } => {
                write!(f, "lz4 decompression failed: {context}")
            }
            Self::PathRejected { reason } => write!(f, "path rejected: {reason}"),
            Self::ExportValidation { reason } => write!(f, "export validation failed: {reason}"),
        }
    }
}

impl std::error::Error for IoError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<CoreError> for IoError {
    fn from(value: CoreError) -> Self {
        Self::Core(value)
    }
}

impl From<CanvasError> for IoError {
    fn from(value: CanvasError) -> Self {
        Self::Core(CoreError::from(value))
    }
}

impl From<std::io::Error> for IoError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}
