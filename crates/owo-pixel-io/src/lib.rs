//! File format codecs for OwO Pixel (`.opix`, PNG, GIF, JSON, CLUT, `.aseprite`).

use owo_pixel_core::{CanvasError, CanvasSize};

/// Canonical 4-byte magic prefix for `.opix` project files.
pub const OPIX_MAGIC: &[u8; 4] = b"OPIX";
/// Canonical `.opix` header format version.
pub const OPIX_FORMAT_VERSION: u16 = 1;

/// Validate canvas dimensions prior to codec allocation.
pub const fn validate_import_bounds(width: u16, height: u16) -> Result<CanvasSize, CanvasError> {
    CanvasSize::new(width, height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opix_header_constants_and_bounds_check() {
        assert_eq!(OPIX_MAGIC, b"OPIX");
        assert_eq!(OPIX_FORMAT_VERSION, 1);
        assert!(validate_import_bounds(64, 64).is_ok());
        assert!(validate_import_bounds(0, 64).is_err());
    }
}
