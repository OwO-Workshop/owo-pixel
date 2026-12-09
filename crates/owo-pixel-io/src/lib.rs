//! File format codecs for OwO Pixel (`.opix`, PNG, GIF, JSON, CLUT, `.aseprite`).

mod error;
mod fs;
mod opix;

pub use error::IoError;
pub use fs::{load_opix, resolve_confined_path, save_opix_atomic, write_atomic};
pub use opix::{
    DEFAULT_MAX_DECOMPRESSED_CEL_BYTES, DEFAULT_MAX_FILE_BYTES, DEFAULT_MAX_METADATA_BYTES,
    DEFAULT_MAX_METADATA_ENTRIES, MAX_METADATA_KEY_BYTES, MAX_METADATA_VALUE_BYTES, MAX_NAME_BYTES,
    OPIX_MAGIC_V1, OpixDecodeLimits, OpixMetadata, OpixProject, decode_opix, encode_document,
    encode_opix,
};

/// Canonical 4-byte magic prefix for `.opix` project files.
pub const OPIX_MAGIC: &[u8; 4] = b"OPIX";
/// Canonical `.opix` header format version.
pub const OPIX_FORMAT_VERSION: u16 = 1;

#[cfg(test)]
mod tests {
    use super::*;
    use owo_pixel_core::CanvasSize;

    #[test]
    fn opix_header_constants_and_core_bounds() {
        assert_eq!(OPIX_MAGIC, b"OPIX");
        assert_eq!(OPIX_FORMAT_VERSION, 1);
        assert_eq!(OPIX_MAGIC_V1, b"OPIX\0\x01");
        assert!(CanvasSize::new(64, 64).is_ok());
        assert!(CanvasSize::new(0, 64).is_err());
    }
}
