//! File format codecs for OwO Pixel (`.opix`, PNG, GIF, JSON, CLUT, `.aseprite`).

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
        assert!(CanvasSize::new(64, 64).is_ok());
        assert!(CanvasSize::new(0, 64).is_err());
    }
}
