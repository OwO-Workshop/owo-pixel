//! File format codecs for OwO Pixel (`.opix`, PNG, GIF, JSON, CLUT, `.aseprite`).

mod ambient;
mod aseprite;
mod clut;
mod error;
mod fs;
mod gif;
mod json;
mod opix;
mod png;
mod spritesheet;

pub use ambient::{
    OWO_MUX_AMBIENT_DEFAULT_FPS, OWO_MUX_AMBIENT_DEFAULT_FRAME_DURATION_MS,
    OWO_MUX_AMBIENT_DEFAULT_HEIGHT, OWO_MUX_AMBIENT_DEFAULT_WIDTH, OWO_MUX_AMBIENT_MAX_FPS,
    OWO_MUX_AMBIENT_MAX_HEIGHT, OWO_MUX_AMBIENT_MAX_ID_BYTES, OWO_MUX_AMBIENT_MAX_LABEL_BYTES,
    OWO_MUX_AMBIENT_MAX_WIDTH, OWO_MUX_AMBIENT_MIN_FPS, OWO_MUX_AMBIENT_MIN_HEIGHT,
    OWO_MUX_AMBIENT_MIN_WIDTH, OWO_MUX_AMBIENT_SCHEMA_VERSION, OwoMuxAmbientBundle,
    OwoMuxAmbientExportResult, OwoMuxAmbientOptions, encode_owo_mux_ambient,
    export_owo_mux_ambient_atomic, validate_owo_mux_ambient_dimensions,
    validate_owo_mux_ambient_id,
};
pub use aseprite::{
    ASEPRITE_FRAME_MAGIC, ASEPRITE_HEADER_MAGIC, AsepriteDecodeLimits, AsepriteDecodeOutput,
    AsepriteWarning, CHUNK_CEL, CHUNK_LAYER, CHUNK_PALETTE, CHUNK_SLICE, CHUNK_TAGS, CHUNK_TILESET,
    CHUNK_USER_DATA, DEFAULT_MAX_ASEPRITE_CHUNKS_PER_FRAME, DEFAULT_MAX_ASEPRITE_TOTAL_CHUNKS,
    decode_aseprite, encode_aseprite, load_aseprite, save_aseprite_atomic,
};

pub use clut::{
    ClutExportOptions, ClutExportOutput, OWO_ENGINE_LUT_BYTES, encode_owo_engine_clut,
    export_owo_engine_clut_atomic,
};
pub use error::IoError;
pub use fs::{load_opix, resolve_confined_path, save_opix_atomic, write_atomic};
pub use gif::{
    GIF89A_HEADER, GifExportOptions, GifLoopCount, duration_ms_to_centiseconds, encode_gif,
    export_gif_atomic,
};
pub use opix::{
    DEFAULT_MAX_DECOMPRESSED_CEL_BYTES, DEFAULT_MAX_FILE_BYTES, DEFAULT_MAX_METADATA_BYTES,
    DEFAULT_MAX_METADATA_ENTRIES, MAX_METADATA_KEY_BYTES, MAX_METADATA_VALUE_BYTES, MAX_NAME_BYTES,
    OPIX_MAGIC_V1, OpixDecodeLimits, OpixMetadata, OpixProject, decode_opix, encode_document,
    encode_opix,
};
pub use png::{
    MAX_EXPORT_PIXELS, MAX_EXPORT_SHEET_DIM, PNG_SIGNATURE, SpriteSheetFrameRect,
    SpriteSheetGeometry, SpriteSheetLayout, compute_spritesheet_geometry, encode_frame_png,
    encode_png_indexed, encode_png_rgba, encode_spritesheet_png, export_png_atomic,
    export_spritesheet_png_atomic,
};
pub use spritesheet::{
    AsepriteJsonOptions, OWO_BUDDY_FRAMES_PER_POSE, OWO_BUDDY_LOGICAL_SIZE,
    OWO_BUDDY_MAX_COLORS_PER_FRAME, OWO_BUDDY_POSE_COUNT, OWO_BUDDY_TOTAL_FRAMES, OwoBuddyOptions,
    OwoBuddyValidation, SpriteSlice, SpriteSliceKey, encode_aseprite_json, encode_owo_buddy_json,
    export_aseprite_spritesheet_atomic, export_owo_buddy_atomic, validate_owo_buddy,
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
