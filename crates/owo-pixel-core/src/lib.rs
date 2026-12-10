//! Zero-float deterministic core for OwO Pixel (`no_std`).
//!
//! Compiles identically on `aarch64-apple-darwin`, `x86_64-unknown-linux-gnu`,
//! and `wasm32-unknown-unknown`.
#![no_std]
#![deny(clippy::float_arithmetic)]
#![forbid(
    clippy::disallowed_types,
    clippy::disallowed_methods,
    clippy::float_cmp,
    clippy::float_cmp_const
)]

extern crate alloc;

mod blend;
mod buffer;
mod color;
mod command;
mod document;
mod selection;
#[cfg(feature = "sim")]
pub mod sim;
mod timeline;
mod tools;

pub(crate) use blend::div255;
pub use blend::{BlendMode, blend_channel, blend_pixel};
pub use buffer::{Indexed4Buffer, Indexed8Buffer, PixelBuffer, PixelValue, Rgba32Buffer};
pub use color::{ColorMode, Palette, Rgba8};
pub use command::{
    ActorId, BatchId, CommandBus, DirtyRect, HistoryBatchInfo, HistoryLimits, PixelCommand,
    PixelEdit, PixelEvent, PixelEventKind,
};
pub use document::{
    AnimationTag, Cel, CelDataId, Document, DocumentLimits, Frame, FrameId, Layer, LayerId,
    LayerKind, TagDirection,
};
pub use selection::{Connectivity, SelectionMask, SelectionOp};
pub use timeline::{
    MAX_ONION_SKIN_FRAMES, OnionSkinConfig, OnionSkinPlacement, PlaybackState, PlaybackTick,
    TimelinePlayer, composite_onion_skin, composite_onion_skin_in_tag,
};
pub use tools::{
    BayerMatrix, BrushFill, FlipAxis, MirrorMode, RampAxis, Rotate90, ShapeFillMode, ToolOptions,
    bresenham_line, draw_ellipse, draw_eraser, draw_line, draw_pencil, draw_rect,
    expand_mirror_coords, eyedropper_cel, eyedropper_composite, flip_cel, flood_fill,
    palette_quantize, palette_remap, palette_swap, pixel_perfect_stroke, rotate_cel_90,
    tile_offset_cel,
};

/// Minimum logical canvas dimension permitted by `schemas/v1/pixel.schema.json`.
pub const MIN_CANVAS_DIM: u16 = 8;
/// Maximum logical canvas dimension permitted by `schemas/v1/pixel.schema.json`.
pub const MAX_CANVAS_DIM: u16 = 2048;
/// Default maximum logical canvas dimension from `schemas/v1/pixel.schema.json`.
pub const DEFAULT_MAX_CANVAS_DIM: u16 = 1024;
/// Hard ceiling on animation frames per document from `schemas/v1/pixel.schema.json`.
pub const MAX_FRAMES: usize = 1024;
/// Default maximum animation frames per document from `schemas/v1/pixel.schema.json`.
pub const DEFAULT_MAX_FRAMES: usize = 256;
/// Hard ceiling on layers per document from `schemas/v1/pixel.schema.json`.
pub const MAX_LAYERS: usize = 128;
/// Default maximum layers per document from `schemas/v1/pixel.schema.json`.
pub const DEFAULT_MAX_LAYERS: usize = 64;
/// Maximum palette entries for `ColorMode::Indexed4`.
pub const MAX_PALETTE_INDEXED4: usize = 16;
/// Maximum palette entries for `ColorMode::Indexed8`.
pub const MAX_PALETTE_INDEXED8: usize = 256;
/// Hard ceiling on named animation tags per document.
pub const MAX_TAGS: usize = 256;
/// Minimum undo batches retained per document from `schemas/v1/pixel.schema.json`.
pub const MIN_UNDO_BATCHES: usize = 1;
/// Maximum undo batches retained per document from `schemas/v1/pixel.schema.json`.
pub const MAX_UNDO_BATCHES: usize = 500;
/// Default undo batches retained per document from `schemas/v1/pixel.schema.json`.
pub const DEFAULT_MAX_UNDO_BATCHES: usize = 100;
/// Maximum UTF-8 byte length for an `ActorId::Agent` session identifier.
pub const MAX_ACTOR_SESSION_ID_LEN: usize = 128;
/// Maximum UTF-8 byte length for a batch label.
pub const MAX_BATCH_LABEL_LEN: usize = 128;
/// Maximum UTF-8 byte length for a layer name.
pub const MAX_LAYER_NAME_LEN: usize = 256;

/// Validation error for bounded canvas dimensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CanvasError {
    /// Width or height is outside `[MIN_CANVAS_DIM, MAX_CANVAS_DIM]`.
    DimensionOutOfBounds { width: u16, height: u16 },
}

/// Fail-closed error type for all `owo-pixel-core` operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoreError {
    Canvas(CanvasError),
    LimitExceeded {
        kind: &'static str,
        limit: usize,
        requested: usize,
    },
    InvalidPaletteIndex {
        index: u8,
        max_entries: usize,
    },
    PaletteSizeExceeded {
        max_entries: usize,
        len: usize,
    },
    NoTransparentPaletteIndex,
    InvalidBufferDimensions {
        width: u16,
        height: u16,
    },
    BufferLengthMismatch {
        expected: usize,
        actual: usize,
    },
    ColorModeMismatch {
        expected: ColorMode,
        actual: ColorMode,
    },
    OutOfBounds {
        x: i32,
        y: i32,
    },
    LayerNotFound(LayerId),
    NotAGroup(LayerId),
    CannotHaveCelOnGroup(LayerId),
    LayerLocked(LayerId),
    CannotDeleteLastLayer,
    InvalidLayerName,
    CycleDetected {
        layer: LayerId,
        new_parent: LayerId,
    },
    InvalidIndex {
        index: usize,
        len: usize,
    },
    FrameNotFound(FrameId),
    CannotDeleteLastFrame,
    InvalidFrameDuration,
    CelNotFound {
        layer: LayerId,
        frame: FrameId,
    },
    InvalidTagName,
    DuplicateTagName,
    TagNotFound,
    InvalidTagRange {
        from_frame: usize,
        to_frame: usize,
        frame_count: usize,
    },
    AllocationOverflow,
    InvalidActorId,
    InvalidBatchLabel,
    BatchAlreadyOpen(BatchId),
    BatchNotFound(BatchId),
    BatchActorMismatch {
        batch_id: BatchId,
    },
    NothingToUndo,
    NothingToRedo,
    InvalidEventReplay,
    EmptyRamp,
    InvalidPaletteRemap,
    UnsupportedColorMode,
}

impl From<CanvasError> for CoreError {
    fn from(value: CanvasError) -> Self {
        Self::Canvas(value)
    }
}

/// Validated logical pixel canvas dimensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CanvasSize {
    width: u16,
    height: u16,
}

impl CanvasSize {
    /// Construct a bounded canvas size, rejecting dimensions outside `[8, 2048]`.
    pub const fn new(width: u16, height: u16) -> Result<Self, CanvasError> {
        if width < MIN_CANVAS_DIM
            || width > MAX_CANVAS_DIM
            || height < MIN_CANVAS_DIM
            || height > MAX_CANVAS_DIM
        {
            return Err(CanvasError::DimensionOutOfBounds { width, height });
        }
        Ok(Self { width, height })
    }

    pub const fn width(self) -> u16 {
        self.width
    }

    pub const fn height(self) -> u16 {
        self.height
    }

    /// Total logical pixels (`width * height`) computed in `u32` without overflow.
    pub const fn pixel_count(self) -> u32 {
        (self.width as u32) * (self.height as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_preset_bounds_and_rejects_out_of_range() {
        let buddy = CanvasSize::new(16, 16).expect("16x16 OwO Buddy preset is valid");
        assert_eq!(buddy.pixel_count(), 256);

        let clut = CanvasSize::new(128, 128).expect("128x128 CLUT preset is valid");
        assert_eq!(clut.width(), 128);
        assert_eq!(clut.height(), 128);

        assert_eq!(
            CanvasSize::new(7, 16),
            Err(CanvasError::DimensionOutOfBounds {
                width: 7,
                height: 16
            })
        );
        assert_eq!(
            CanvasSize::new(2049, 16),
            Err(CanvasError::DimensionOutOfBounds {
                width: 2049,
                height: 16
            })
        );
    }
}
