//! Transactional `PixelCommand` / `PixelEvent` bus, `ActorId` attribution,
//! `BatchId` atomic grouping, bounded undo/redo compaction, and deterministic
//! event-log replay (`no_std`, zero floats).

use alloc::collections::VecDeque;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::{
    BayerMatrix, BlendMode, BrushFill, CanvasSize, Connectivity, CoreError,
    DEFAULT_MAX_UNDO_BATCHES, Document, FlipAxis, FrameId, LayerId, LayerKind,
    MAX_ACTOR_SESSION_ID_LEN, MAX_BATCH_LABEL_LEN, MAX_UNDO_BATCHES, MIN_UNDO_BATCHES, Palette,
    PixelBuffer, PixelValue, Rgba8, Rotate90, SelectionMask, ShapeFillMode, TagDirection,
    ToolOptions, draw_ellipse, draw_eraser, draw_line, draw_pencil, draw_rect, flip_cel,
    flood_fill, palette_quantize, palette_remap, palette_swap, rotate_cel_90, tile_offset_cel,
};

/// Minimal non-empty canvas-clamped dirty rectangle (`w > 0 && h > 0`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirtyRect {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

impl DirtyRect {
    /// Construct a validated dirty rectangle clamped within `canvas`.
    pub const fn new(x: u16, y: u16, w: u16, h: u16, canvas: CanvasSize) -> Option<Self> {
        if w == 0 || h == 0 {
            return None;
        }
        let max_x = (x as u32) + (w as u32);
        let max_y = (y as u32) + (h as u32);
        if max_x > (canvas.width() as u32) || max_y > (canvas.height() as u32) {
            return None;
        }
        Some(Self { x, y, w, h })
    }

    /// Full-canvas dirty rectangle.
    pub const fn full_canvas(canvas: CanvasSize) -> Self {
        Self {
            x: 0,
            y: 0,
            w: canvas.width(),
            h: canvas.height(),
        }
    }

    /// Single-pixel (`1x1`) dirty rectangle if `(x, y)` lies within `canvas`.
    pub const fn from_point(x: u16, y: u16, canvas: CanvasSize) -> Option<Self> {
        Self::new(x, y, 1, 1, canvas)
    }

    /// Minimal bounding rectangle covering both `self` and `other`.
    pub const fn union(self, other: Self) -> Self {
        let min_x = if self.x < other.x { self.x } else { other.x };
        let min_y = if self.y < other.y { self.y } else { other.y };
        let self_end_x = (self.x as u32) + (self.w as u32);
        let other_end_x = (other.x as u32) + (other.w as u32);
        let max_x = if self_end_x > other_end_x {
            self_end_x
        } else {
            other_end_x
        };
        let self_end_y = (self.y as u32) + (self.h as u32);
        let other_end_y = (other.y as u32) + (other.h as u32);
        let max_y = if self_end_y > other_end_y {
            self_end_y
        } else {
            other_end_y
        };
        let span_x = max_x - (min_x as u32);
        let span_y = max_y - (min_y as u32);
        Self {
            x: min_x,
            y: min_y,
            w: if span_x > (u16::MAX as u32) {
                u16::MAX
            } else {
                span_x as u16
            },
            h: if span_y > (u16::MAX as u32) {
                u16::MAX
            } else {
                span_y as u16
            },
        }
    }

    /// Combine two optional dirty rectangles.
    pub const fn union_opt(a: Option<Self>, b: Option<Self>) -> Option<Self> {
        match (a, b) {
            (Some(l), Some(r)) => Some(l.union(r)),
            (Some(l), None) => Some(l),
            (None, Some(r)) => Some(r),
            (None, None) => None,
        }
    }

    /// Clamp a signed rectangle `(x, y, w, h)` to the visible `canvas`, returning `None` if disjoint.
    pub fn clamp_signed(x: i32, y: i32, w: u16, h: u16, canvas: CanvasSize) -> Option<Self> {
        if w == 0 || h == 0 {
            return None;
        }
        let cw = i32::from(canvas.width());
        let ch = i32::from(canvas.height());
        let end_x = x.saturating_add(i32::from(w));
        let end_y = y.saturating_add(i32::from(h));
        let min_x = x.max(0);
        let min_y = y.max(0);
        let max_x = end_x.min(cw);
        let max_y = end_y.min(ch);
        if min_x >= max_x || min_y >= max_y {
            return None;
        }
        Some(Self {
            x: min_x as u16,
            y: min_y as u16,
            w: (max_x - min_x) as u16,
            h: (max_y - min_y) as u16,
        })
    }
}

/// Attribution of a command or event to either a human operator or an agent session.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ActorId {
    Human,
    Agent(String),
}

impl ActorId {
    /// Construct a validated agent actor identity (non-empty, bounded, no ASCII control chars).
    pub fn agent(session_id: impl Into<String>) -> Result<Self, CoreError> {
        let id = Self::Agent(session_id.into());
        id.validate()?;
        Ok(id)
    }

    /// Validate actor invariants fail-closed.
    pub fn validate(&self) -> Result<(), CoreError> {
        match self {
            Self::Human => Ok(()),
            Self::Agent(session_id) => {
                if session_id.is_empty()
                    || session_id.len() > MAX_ACTOR_SESSION_ID_LEN
                    || session_id.bytes().any(|b| b < 0x20 || b == 0x7F)
                {
                    return Err(CoreError::InvalidActorId);
                }
                Ok(())
            }
        }
    }

    pub const fn is_human(&self) -> bool {
        matches!(self, Self::Human)
    }

    pub const fn is_agent(&self) -> bool {
        matches!(self, Self::Agent(_))
    }
}

/// Stable monotonic identifier grouping one or more commands into a single reversible batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BatchId(pub u64);

/// Bounded undo/redo history policy aligned with `schemas/v1/pixel.schema.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryLimits {
    pub max_undo_batches: usize,
    pub collapse_agent_batches: bool,
}

impl Default for HistoryLimits {
    fn default() -> Self {
        Self {
            max_undo_batches: DEFAULT_MAX_UNDO_BATCHES,
            collapse_agent_batches: true,
        }
    }
}

impl HistoryLimits {
    /// Construct validated history limits within `[MIN_UNDO_BATCHES, MAX_UNDO_BATCHES]`.
    pub const fn new(
        max_undo_batches: usize,
        collapse_agent_batches: bool,
    ) -> Result<Self, CoreError> {
        if max_undo_batches < MIN_UNDO_BATCHES || max_undo_batches > MAX_UNDO_BATCHES {
            return Err(CoreError::LimitExceeded {
                kind: "max_undo_batches",
                limit: MAX_UNDO_BATCHES,
                requested: max_undo_batches,
            });
        }
        Ok(Self {
            max_undo_batches,
            collapse_agent_batches,
        })
    }
}

/// Single pixel coordinate + value pair inside [`PixelCommand::PaintPixels`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelEdit {
    pub x: i32,
    pub y: i32,
    pub value: PixelValue,
}

/// Typed transactional document mutation routed through [`CommandBus`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PixelCommand {
    SetPixel {
        layer_id: LayerId,
        frame_id: FrameId,
        x: i32,
        y: i32,
        value: PixelValue,
    },
    PaintPixels {
        layer_id: LayerId,
        frame_id: FrameId,
        pixels: Vec<PixelEdit>,
    },
    PutCel {
        layer_id: LayerId,
        frame_id: FrameId,
        x: i32,
        y: i32,
        buffer: PixelBuffer,
    },
    RemoveCel {
        layer_id: LayerId,
        frame_id: FrameId,
    },
    LinkCel {
        layer_id: LayerId,
        src_frame_id: FrameId,
        dst_frame_id: FrameId,
    },
    UnlinkCel {
        layer_id: LayerId,
        frame_id: FrameId,
    },
    SetCelOpacity {
        layer_id: LayerId,
        frame_id: FrameId,
        opacity: u8,
    },
    TrimCel {
        layer_id: LayerId,
        frame_id: FrameId,
    },
    AddLayer {
        name: String,
        kind: LayerKind,
        parent: Option<LayerId>,
    },
    RemoveLayer {
        layer_id: LayerId,
    },
    ReorderLayer {
        layer_id: LayerId,
        new_parent: Option<LayerId>,
        index: usize,
    },
    SetLayerVisible {
        layer_id: LayerId,
        visible: bool,
    },
    SetLayerLocked {
        layer_id: LayerId,
        locked: bool,
    },
    SetLayerOpacity {
        layer_id: LayerId,
        opacity: u8,
    },
    SetLayerBlendMode {
        layer_id: LayerId,
        blend_mode: BlendMode,
    },
    AddFrame {
        duration_ms: u32,
    },
    InsertFrame {
        index: usize,
        duration_ms: u32,
    },
    RemoveFrame {
        index: usize,
    },
    ReorderFrame {
        from_index: usize,
        to_index: usize,
    },
    SetFrameDuration {
        index: usize,
        duration_ms: u32,
    },
    AddTag {
        name: String,
        from_frame: usize,
        to_frame: usize,
        direction: TagDirection,
    },
    RemoveTag {
        name: String,
    },
    SetPalette {
        palette: Palette,
    },
    SetPaletteEntry {
        index: u8,
        color: Rgba8,
    },
    SetWrap {
        wrap_x: bool,
        wrap_y: bool,
    },
    DrawPencil {
        layer_id: LayerId,
        frame_id: FrameId,
        points: Vec<(i32, i32)>,
        pixel_perfect: bool,
        fill: BrushFill,
        options: ToolOptions,
    },
    DrawEraser {
        layer_id: LayerId,
        frame_id: FrameId,
        points: Vec<(i32, i32)>,
        pixel_perfect: bool,
        options: ToolOptions,
    },
    DrawLine {
        layer_id: LayerId,
        frame_id: FrameId,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        fill: BrushFill,
        options: ToolOptions,
    },
    DrawRect {
        layer_id: LayerId,
        frame_id: FrameId,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        mode: ShapeFillMode,
        fill: BrushFill,
        options: ToolOptions,
    },
    DrawEllipse {
        layer_id: LayerId,
        frame_id: FrameId,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        mode: ShapeFillMode,
        fill: BrushFill,
        options: ToolOptions,
    },
    FloodFill {
        layer_id: LayerId,
        frame_id: FrameId,
        x: i32,
        y: i32,
        connectivity: Connectivity,
        tolerance: u8,
        fill: BrushFill,
        options: ToolOptions,
    },
    FlipCel {
        layer_id: LayerId,
        frame_id: FrameId,
        axis: FlipAxis,
        selection: Option<SelectionMask>,
    },
    RotateCel90 {
        layer_id: LayerId,
        frame_id: FrameId,
        rotation: Rotate90,
        selection: Option<SelectionMask>,
    },
    TileOffsetCel {
        layer_id: LayerId,
        frame_id: FrameId,
        dx: i32,
        dy: i32,
        selection: Option<SelectionMask>,
    },
    PaletteSwap {
        index_a: u8,
        index_b: u8,
        remap_pixels: bool,
    },
    PaletteRemap {
        mapping: Vec<u8>,
    },
    PaletteQuantize {
        target_palette: Palette,
        dither: Option<BayerMatrix>,
    },
}

impl PixelCommand {
    /// Human-readable default label for standalone single-command undo entries.
    pub const fn default_label(&self) -> &'static str {
        match self {
            Self::SetPixel { .. } => "set_pixel",
            Self::PaintPixels { .. } => "paint_pixels",
            Self::PutCel { .. } => "put_cel",
            Self::RemoveCel { .. } => "remove_cel",
            Self::LinkCel { .. } => "link_cel",
            Self::UnlinkCel { .. } => "unlink_cel",
            Self::SetCelOpacity { .. } => "set_cel_opacity",
            Self::TrimCel { .. } => "trim_cel",
            Self::AddLayer { .. } => "add_layer",
            Self::RemoveLayer { .. } => "remove_layer",
            Self::ReorderLayer { .. } => "reorder_layer",
            Self::SetLayerVisible { .. } => "set_layer_visible",
            Self::SetLayerLocked { .. } => "set_layer_locked",
            Self::SetLayerOpacity { .. } => "set_layer_opacity",
            Self::SetLayerBlendMode { .. } => "set_layer_blend_mode",
            Self::AddFrame { .. } => "add_frame",
            Self::InsertFrame { .. } => "insert_frame",
            Self::RemoveFrame { .. } => "remove_frame",
            Self::ReorderFrame { .. } => "reorder_frame",
            Self::SetFrameDuration { .. } => "set_frame_duration",
            Self::AddTag { .. } => "add_tag",
            Self::RemoveTag { .. } => "remove_tag",
            Self::SetPalette { .. } => "set_palette",
            Self::SetPaletteEntry { .. } => "set_palette_entry",
            Self::SetWrap { .. } => "set_wrap",
            Self::DrawPencil { .. } => "draw_pencil",
            Self::DrawEraser { .. } => "draw_eraser",
            Self::DrawLine { .. } => "draw_line",
            Self::DrawRect { .. } => "draw_rect",
            Self::DrawEllipse { .. } => "draw_ellipse",
            Self::FloodFill { .. } => "flood_fill",
            Self::FlipCel { .. } => "flip_cel",
            Self::RotateCel90 { .. } => "rotate_cel_90",
            Self::TileOffsetCel { .. } => "tile_offset_cel",
            Self::PaletteSwap { .. } => "palette_swap",
            Self::PaletteRemap { .. } => "palette_remap",
            Self::PaletteQuantize { .. } => "palette_quantize",
        }
    }
}

/// Event payload emitted by [`CommandBus`] for live mirroring and deterministic replay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PixelEventKind {
    BatchStarted {
        batch_id: BatchId,
        label: String,
    },
    CommandApplied {
        command: PixelCommand,
    },
    BatchCommitted {
        batch_id: BatchId,
        label: String,
        command_count: usize,
    },
    BatchAborted {
        batch_id: BatchId,
    },
    Undone {
        batch_id: BatchId,
        label: String,
        command_count: usize,
    },
    Redone {
        batch_id: BatchId,
        label: String,
        command_count: usize,
    },
}

/// Ordered, actor-attributed event emitted by [`CommandBus`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PixelEvent {
    pub seq: u64,
    pub revision: u64,
    pub actor: ActorId,
    pub batch_id: Option<BatchId>,
    pub dirty_rect: Option<DirtyRect>,
    pub kind: PixelEventKind,
}

/// Read-only metadata summarizing an undo/redo stack entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryBatchInfo {
    pub batch_id: BatchId,
    pub actor: ActorId,
    pub label: String,
    pub command_count: usize,
    pub dirty_rect: Option<DirtyRect>,
}

#[derive(Debug, Clone)]
struct HistoryBatch {
    batch_id: BatchId,
    actor: ActorId,
    label: String,
    command_count: usize,
    dirty_rect: Option<DirtyRect>,
    before_doc: Document,
    after_doc: Document,
}

impl HistoryBatch {
    fn info(&self) -> HistoryBatchInfo {
        HistoryBatchInfo {
            batch_id: self.batch_id,
            actor: self.actor.clone(),
            label: self.label.clone(),
            command_count: self.command_count,
            dirty_rect: self.dirty_rect,
        }
    }
}

#[derive(Debug, Clone)]
struct OpenBatch {
    batch_id: BatchId,
    actor: ActorId,
    label: String,
    command_count: usize,
    dirty_rect: Option<DirtyRect>,
    before_doc: Document,
    /// Buffered per-command undo entries when `collapse_agent_batches == false`;
    /// pushed to `undo_stack` only on commit/seal so `abort_batch` never evicts prior history.
    pending_uncollapsed: Vec<HistoryBatch>,
    /// Prior `redo_stack` captured on first mutation so `abort_batch` restores it intact.
    saved_redo_stack: Option<Vec<HistoryBatch>>,
}

fn validate_batch_label(label: &str) -> Result<(), CoreError> {
    if label.len() > MAX_BATCH_LABEL_LEN || label.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return Err(CoreError::InvalidBatchLabel);
    }
    Ok(())
}

/// Transactional command/event bus with batch undo/redo, actor attribution, and bounded history.
#[derive(Debug, Clone)]
pub struct CommandBus {
    doc: Document,
    limits: HistoryLimits,
    revision: u64,
    next_seq: u64,
    next_batch_id: u64,
    undo_stack: VecDeque<HistoryBatch>,
    redo_stack: Vec<HistoryBatch>,
    open_batch: Option<OpenBatch>,
    compacted_batches: u64,
}

impl CommandBus {
    /// Construct a new transactional bus wrapping `doc` with validated [`HistoryLimits`].
    pub fn new(doc: Document, limits: HistoryLimits) -> Result<Self, CoreError> {
        let limits = HistoryLimits::new(limits.max_undo_batches, limits.collapse_agent_batches)?;
        Ok(Self {
            doc,
            limits,
            revision: 0,
            next_seq: 1,
            next_batch_id: 1,
            undo_stack: VecDeque::new(),
            redo_stack: Vec::new(),
            open_batch: None,
            compacted_batches: 0,
        })
    }

    pub fn doc(&self) -> &Document {
        &self.doc
    }

    pub const fn limits(&self) -> HistoryLimits {
        self.limits
    }

    pub const fn revision(&self) -> u64 {
        self.revision
    }

    pub fn undo_len(&self) -> usize {
        self.undo_stack.len()
    }

    pub fn redo_len(&self) -> usize {
        self.redo_stack.len()
    }

    pub const fn compacted_batches(&self) -> u64 {
        self.compacted_batches
    }

    pub fn open_batch_id(&self) -> Option<BatchId> {
        self.open_batch.as_ref().map(|b| b.batch_id)
    }

    /// Snapshot of the undo stack ordered oldest-to-newest.
    pub fn undo_history(&self) -> Vec<HistoryBatchInfo> {
        self.undo_stack.iter().map(HistoryBatch::info).collect()
    }

    /// Snapshot of the redo stack ordered oldest-to-newest (top of stack is last).
    pub fn redo_history(&self) -> Vec<HistoryBatchInfo> {
        self.redo_stack.iter().map(HistoryBatch::info).collect()
    }

    /// Begin an explicit atomic batch owned by `actor`.
    pub fn begin_batch(
        &mut self,
        actor: ActorId,
        label: impl Into<String>,
    ) -> Result<(BatchId, PixelEvent), CoreError> {
        actor.validate()?;
        let label = label.into();
        validate_batch_label(&label)?;

        if let Some(existing) = &self.open_batch {
            return Err(CoreError::BatchAlreadyOpen(existing.batch_id));
        }

        let batch_id = self.alloc_batch_id();
        self.open_batch = Some(OpenBatch {
            batch_id,
            actor: actor.clone(),
            label: label.clone(),
            command_count: 0,
            dirty_rect: None,
            before_doc: self.doc.clone(),
            pending_uncollapsed: Vec::new(),
            saved_redo_stack: None,
        });

        let event = self.emit_event(
            actor,
            Some(batch_id),
            None,
            PixelEventKind::BatchStarted { batch_id, label },
        );
        Ok((batch_id, event))
    }

    /// Execute one [`PixelCommand`] transactionally.
    ///
    /// On any error, `Document`, history stacks, `revision`, and event sequence are untouched.
    pub fn execute(
        &mut self,
        actor: ActorId,
        batch_id: Option<BatchId>,
        command: PixelCommand,
    ) -> Result<PixelEvent, CoreError> {
        actor.validate()?;

        if let Some(bid) = batch_id {
            self.validate_open_batch(&actor, bid)?;
        }

        // Apply on a cloned candidate document so any failure is 100% atomic.
        let mut candidate = self.doc.clone();
        let dirty_rect = apply_command(&mut candidate, &command)?;

        // If a standalone command arrives while an open batch exists, seal the open batch first.
        if batch_id.is_none() {
            self.seal_open_batch_if_any();
        }

        let before_doc = core::mem::replace(&mut self.doc, candidate);
        self.revision = self.revision.saturating_add(1);

        let effective_batch_id = if let Some(bid) = batch_id {
            let collapse = self.limits.collapse_agent_batches || actor.is_human();
            if let Some(open) = self.open_batch.as_mut() {
                if open.saved_redo_stack.is_none() {
                    open.saved_redo_stack = Some(core::mem::take(&mut self.redo_stack));
                }
                open.command_count += 1;
                open.dirty_rect = DirtyRect::union_opt(open.dirty_rect, dirty_rect);
                if !collapse {
                    open.pending_uncollapsed.push(HistoryBatch {
                        batch_id: bid,
                        actor: actor.clone(),
                        label: open.label.clone(),
                        command_count: 1,
                        dirty_rect,
                        before_doc,
                        after_doc: self.doc.clone(),
                    });
                }
            }
            bid
        } else {
            self.redo_stack.clear();
            let bid = self.alloc_batch_id();
            let entry = HistoryBatch {
                batch_id: bid,
                actor: actor.clone(),
                label: command.default_label().to_string(),
                command_count: 1,
                dirty_rect,
                before_doc,
                after_doc: self.doc.clone(),
            };
            self.push_undo_batch(entry);
            bid
        };

        Ok(self.emit_event(
            actor,
            Some(effective_batch_id),
            dirty_rect,
            PixelEventKind::CommandApplied { command },
        ))
    }

    /// Seal an open batch onto the bounded undo stack as a single reversible entry.
    pub fn commit_batch(
        &mut self,
        actor: ActorId,
        batch_id: BatchId,
    ) -> Result<PixelEvent, CoreError> {
        actor.validate()?;
        let open = self.take_open_batch(&actor, batch_id)?;
        let label = open.label.clone();
        let command_count = open.command_count;
        let dirty_rect = open.dirty_rect;
        self.push_open_batch_to_undo(open);

        Ok(self.emit_event(
            actor,
            Some(batch_id),
            dirty_rect,
            PixelEventKind::BatchCommitted {
                batch_id,
                label,
                command_count,
            },
        ))
    }

    /// Abort an open batch and atomically roll back all commands applied inside it.
    pub fn abort_batch(
        &mut self,
        actor: ActorId,
        batch_id: BatchId,
    ) -> Result<PixelEvent, CoreError> {
        actor.validate()?;
        let open = self.take_open_batch(&actor, batch_id)?;

        if open.command_count > 0 {
            self.doc = open.before_doc;
            self.revision = self.revision.saturating_add(1);
            if let Some(saved_redo) = open.saved_redo_stack {
                self.redo_stack = saved_redo;
            }
        }

        Ok(self.emit_event(
            actor,
            Some(batch_id),
            open.dirty_rect,
            PixelEventKind::BatchAborted { batch_id },
        ))
    }

    /// Atomically undo the most recent batch (sealing any non-empty open batch first).
    pub fn undo(&mut self, actor: ActorId) -> Result<PixelEvent, CoreError> {
        actor.validate()?;
        let has_open_work = self
            .open_batch
            .as_ref()
            .is_some_and(|b| b.command_count > 0);
        if self.undo_stack.is_empty() && !has_open_work {
            return Err(CoreError::NothingToUndo);
        }
        self.seal_open_batch_if_any();

        let batch = self.undo_stack.pop_back().ok_or(CoreError::NothingToUndo)?;
        let batch_id = batch.batch_id;
        let label = batch.label.clone();
        let command_count = batch.command_count;
        let dirty_rect = batch.dirty_rect;

        self.doc = batch.before_doc.clone();
        self.revision = self.revision.saturating_add(1);
        self.redo_stack.push(batch);
        if self.redo_stack.len() > self.limits.max_undo_batches {
            let excess = self.redo_stack.len() - self.limits.max_undo_batches;
            self.redo_stack.drain(0..excess);
        }

        Ok(self.emit_event(
            actor,
            Some(batch_id),
            dirty_rect,
            PixelEventKind::Undone {
                batch_id,
                label,
                command_count,
            },
        ))
    }

    /// Atomically redo the most recently undone batch.
    pub fn redo(&mut self, actor: ActorId) -> Result<PixelEvent, CoreError> {
        actor.validate()?;
        if self.redo_stack.is_empty() {
            return Err(CoreError::NothingToRedo);
        }
        self.seal_open_batch_if_any();

        let batch = self.redo_stack.pop().ok_or(CoreError::NothingToRedo)?;
        let batch_id = batch.batch_id;
        let label = batch.label.clone();
        let command_count = batch.command_count;
        let dirty_rect = batch.dirty_rect;

        self.doc = batch.after_doc.clone();
        self.revision = self.revision.saturating_add(1);
        self.push_undo_batch(batch);

        Ok(self.emit_event(
            actor,
            Some(batch_id),
            dirty_rect,
            PixelEventKind::Redone {
                batch_id,
                label,
                command_count,
            },
        ))
    }

    /// Deterministically replay a recorded [`PixelEvent`] log from `initial_doc`.
    ///
    /// Verifies monotonic `seq`, matching `revision`, and matching `dirty_rect` on every step.
    pub fn replay_events(
        initial_doc: Document,
        limits: HistoryLimits,
        events: &[PixelEvent],
    ) -> Result<Self, CoreError> {
        let mut bus = Self::new(initial_doc, limits)?;
        for (idx, event) in events.iter().enumerate() {
            let expected_seq = (idx as u64) + 1;
            if event.seq != expected_seq {
                return Err(CoreError::InvalidEventReplay);
            }
            let replayed = match &event.kind {
                PixelEventKind::BatchStarted { batch_id, label } => {
                    let (bid, ev) = bus.begin_batch(event.actor.clone(), label.clone())?;
                    if bid != *batch_id {
                        return Err(CoreError::InvalidEventReplay);
                    }
                    ev
                }
                PixelEventKind::CommandApplied { command } => {
                    let target_batch =
                        if bus.open_batch_id().is_some() && bus.open_batch_id() == event.batch_id {
                            event.batch_id
                        } else {
                            None
                        };
                    bus.execute(event.actor.clone(), target_batch, command.clone())?
                }
                PixelEventKind::BatchCommitted { batch_id, .. } => {
                    bus.commit_batch(event.actor.clone(), *batch_id)?
                }
                PixelEventKind::BatchAborted { batch_id } => {
                    bus.abort_batch(event.actor.clone(), *batch_id)?
                }
                PixelEventKind::Undone { .. } => bus.undo(event.actor.clone())?,
                PixelEventKind::Redone { .. } => bus.redo(event.actor.clone())?,
            };
            if replayed != *event {
                return Err(CoreError::InvalidEventReplay);
            }
        }
        Ok(bus)
    }

    /// Deterministic BLAKE3 digest of the full composited document + history state.
    pub fn state_hash(&self) -> Result<[u8; 32], CoreError> {
        let mut hasher = blake3::Hasher::new();
        hasher.update(&self.doc.size().width().to_le_bytes());
        hasher.update(&self.doc.size().height().to_le_bytes());
        hasher.update(&[
            self.doc.color_mode() as u8,
            u8::from(self.doc.wrap_x()),
            u8::from(self.doc.wrap_y()),
        ]);
        hasher.update(&(self.doc.layer_count() as u64).to_le_bytes());
        hasher.update(&(self.doc.frames().len() as u64).to_le_bytes());
        for (i, frame) in self.doc.frames().iter().enumerate() {
            hasher.update(&frame.id.0.to_le_bytes());
            hasher.update(&frame.duration_ms.to_le_bytes());
            hasher.update(&self.doc.composite_frame_hash(i)?);
        }
        hasher.update(&(self.doc.tags().len() as u64).to_le_bytes());
        for tag in self.doc.tags() {
            hasher.update(&(tag.name.len() as u64).to_le_bytes());
            hasher.update(tag.name.as_bytes());
            hasher.update(&(tag.from_frame as u64).to_le_bytes());
            hasher.update(&(tag.to_frame as u64).to_le_bytes());
            hasher.update(&[tag.direction as u8]);
        }
        hasher.update(&self.revision.to_le_bytes());
        hasher.update(&(self.undo_stack.len() as u64).to_le_bytes());
        hasher.update(&(self.redo_stack.len() as u64).to_le_bytes());
        hasher.update(&self.compacted_batches.to_le_bytes());
        Ok(*hasher.finalize().as_bytes())
    }

    fn alloc_batch_id(&mut self) -> BatchId {
        let id = BatchId(self.next_batch_id);
        self.next_batch_id = self.next_batch_id.saturating_add(1);
        id
    }

    fn emit_event(
        &mut self,
        actor: ActorId,
        batch_id: Option<BatchId>,
        dirty_rect: Option<DirtyRect>,
        kind: PixelEventKind,
    ) -> PixelEvent {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        PixelEvent {
            seq,
            revision: self.revision,
            actor,
            batch_id,
            dirty_rect,
            kind,
        }
    }

    fn push_undo_batch(&mut self, batch: HistoryBatch) {
        self.undo_stack.push_back(batch);
        while self.undo_stack.len() > self.limits.max_undo_batches {
            let _ = self.undo_stack.pop_front();
            self.compacted_batches = self.compacted_batches.saturating_add(1);
        }
    }

    fn validate_open_batch(
        &self,
        actor: &ActorId,
        batch_id: BatchId,
    ) -> Result<&OpenBatch, CoreError> {
        let open = self
            .open_batch
            .as_ref()
            .ok_or(CoreError::BatchNotFound(batch_id))?;
        if open.batch_id != batch_id {
            return Err(CoreError::BatchNotFound(batch_id));
        }
        if &open.actor != actor {
            return Err(CoreError::BatchActorMismatch { batch_id });
        }
        Ok(open)
    }

    fn take_open_batch(
        &mut self,
        actor: &ActorId,
        batch_id: BatchId,
    ) -> Result<OpenBatch, CoreError> {
        let _ = self.validate_open_batch(actor, batch_id)?;
        self.open_batch
            .take()
            .ok_or(CoreError::BatchNotFound(batch_id))
    }

    fn push_open_batch_to_undo(&mut self, open: OpenBatch) {
        if open.command_count == 0 {
            return;
        }
        let collapse = self.limits.collapse_agent_batches || open.actor.is_human();
        if collapse {
            let entry = HistoryBatch {
                batch_id: open.batch_id,
                actor: open.actor,
                label: open.label,
                command_count: open.command_count,
                dirty_rect: open.dirty_rect,
                before_doc: open.before_doc,
                after_doc: self.doc.clone(),
            };
            self.push_undo_batch(entry);
        } else {
            for step in open.pending_uncollapsed {
                self.push_undo_batch(step);
            }
        }
    }

    fn seal_open_batch_if_any(&mut self) {
        if let Some(open) = self.open_batch.take() {
            self.push_open_batch_to_undo(open);
        }
    }
}

/// Resolve a pixel coordinate respecting `wrap_x`/`wrap_y`, returning canvas `(u16, u16)`.
fn resolve_canvas_point(doc: &Document, x: i32, y: i32) -> Result<(u16, u16), CoreError> {
    let cw = i32::from(doc.size().width());
    let ch = i32::from(doc.size().height());
    let rx = if doc.wrap_x() {
        x.rem_euclid(cw)
    } else if x >= 0 && x < cw {
        x
    } else {
        return Err(CoreError::OutOfBounds { x, y });
    };
    let ry = if doc.wrap_y() {
        y.rem_euclid(ch)
    } else if y >= 0 && y < ch {
        y
    } else {
        return Err(CoreError::OutOfBounds { x, y });
    };
    Ok((rx as u16, ry as u16))
}

/// Read the current stored pixel value at canvas `(px, py)` inside `(layer_id, frame_id)`, if any.
fn read_cel_pixel(
    doc: &Document,
    layer_id: LayerId,
    frame_id: FrameId,
    px: u16,
    py: u16,
) -> Option<PixelValue> {
    let cel = doc.cel(layer_id, frame_id)?;
    let buf = doc.cel_buffer(cel.data_id)?;
    let mut sx = i32::from(px);
    let mut sy = i32::from(py);
    let min_x = cel.x;
    let min_y = cel.y;
    let max_x = min_x.checked_add(i32::from(buf.width()) - 1)?;
    let max_y = min_y.checked_add(i32::from(buf.height()) - 1)?;
    if doc.wrap_x() && (sx < min_x || sx > max_x) {
        let cw = i32::from(doc.size().width());
        if sx - cw >= min_x && sx - cw <= max_x {
            sx -= cw;
        } else if sx + cw >= min_x && sx + cw <= max_x {
            sx += cw;
        }
    }
    if doc.wrap_y() && (sy < min_y || sy > max_y) {
        let ch = i32::from(doc.size().height());
        if sy - ch >= min_y && sy - ch <= max_y {
            sy -= ch;
        } else if sy + ch >= min_y && sy + ch <= max_y {
            sy += ch;
        }
    }
    if sx < min_x || sx > max_x || sy < min_y || sy > max_y {
        return None;
    }
    buf.get_pixel((sx - min_x) as u16, (sy - min_y) as u16).ok()
}

fn cel_dirty_rect(doc: &Document, layer_id: LayerId, frame_id: FrameId) -> Option<DirtyRect> {
    let cel = doc.cel(layer_id, frame_id)?;
    let buf = doc.cel_buffer(cel.data_id)?;
    let size = doc.size();
    let cw = i32::from(size.width());
    let ch = i32::from(size.height());
    let end_x = cel.x.saturating_add(i32::from(buf.width()));
    let end_y = cel.y.saturating_add(i32::from(buf.height()));

    let x_intersects = cel.x < cw && end_x > 0;
    let y_intersects = cel.y < ch && end_y > 0;
    if (!doc.wrap_x() && !x_intersects) || (!doc.wrap_y() && !y_intersects) {
        return None;
    }

    let x_wraps = doc.wrap_x() && (cel.x < 0 || end_x > cw);
    let y_wraps = doc.wrap_y() && (cel.y < 0 || end_y > ch);
    if x_wraps || y_wraps {
        return Some(DirtyRect::full_canvas(size));
    }

    DirtyRect::clamp_signed(cel.x, cel.y, buf.width(), buf.height(), size)
}

fn layer_subtree_dirty_rect(doc: &Document, root: LayerId) -> Option<DirtyRect> {
    let mut rect = None;
    let mut stack = Vec::new();
    stack.push(root);
    while let Some(lid) = stack.pop() {
        if let Some(layer) = doc.layer(lid) {
            if layer.kind() == LayerKind::Group {
                stack.extend_from_slice(layer.children());
            } else {
                for frame in doc.frames() {
                    rect = DirtyRect::union_opt(rect, cel_dirty_rect(doc, lid, frame.id));
                }
            }
        }
    }
    rect
}

fn apply_single_pixel(
    doc: &mut Document,
    layer_id: LayerId,
    frame_id: FrameId,
    x: i32,
    y: i32,
    value: PixelValue,
) -> Result<Option<DirtyRect>, CoreError> {
    let (px, py) = resolve_canvas_point(doc, x, y)?;
    let before = read_cel_pixel(doc, layer_id, frame_id, px, py);
    doc.set_pixel(layer_id, frame_id, x, y, value)?;
    let after = read_cel_pixel(doc, layer_id, frame_id, px, py);
    if before == after {
        Ok(None)
    } else {
        Ok(DirtyRect::from_point(px, py, doc.size()))
    }
}

/// Apply one [`PixelCommand`] to `doc`, returning the minimal [`DirtyRect`] affected.
fn apply_command(
    doc: &mut Document,
    command: &PixelCommand,
) -> Result<Option<DirtyRect>, CoreError> {
    let size = doc.size();
    match command {
        PixelCommand::SetPixel {
            layer_id,
            frame_id,
            x,
            y,
            value,
        } => apply_single_pixel(doc, *layer_id, *frame_id, *x, *y, *value),
        PixelCommand::PaintPixels {
            layer_id,
            frame_id,
            pixels,
        } => {
            // Validate layer/frame writability even if `pixels` is empty.
            let layer = doc
                .layer(*layer_id)
                .ok_or(CoreError::LayerNotFound(*layer_id))?;
            if layer.kind() != LayerKind::Image {
                return Err(CoreError::CannotHaveCelOnGroup(*layer_id));
            }
            if doc.is_layer_effectively_locked(*layer_id)? {
                return Err(CoreError::LayerLocked(*layer_id));
            }
            if !doc.frames().iter().any(|f| f.id == *frame_id) {
                return Err(CoreError::FrameNotFound(*frame_id));
            }
            let mut dirty = None;
            for edit in pixels {
                let step =
                    apply_single_pixel(doc, *layer_id, *frame_id, edit.x, edit.y, edit.value)?;
                dirty = DirtyRect::union_opt(dirty, step);
            }
            Ok(dirty)
        }
        PixelCommand::PutCel {
            layer_id,
            frame_id,
            x,
            y,
            buffer,
        } => {
            let before = cel_dirty_rect(doc, *layer_id, *frame_id);
            let _ = doc.put_cel(*layer_id, *frame_id, *x, *y, buffer.clone())?;
            let after = cel_dirty_rect(doc, *layer_id, *frame_id);
            Ok(DirtyRect::union_opt(before, after))
        }
        PixelCommand::RemoveCel { layer_id, frame_id } => {
            let before = cel_dirty_rect(doc, *layer_id, *frame_id);
            doc.remove_cel(*layer_id, *frame_id)?;
            Ok(before)
        }
        PixelCommand::LinkCel {
            layer_id,
            src_frame_id,
            dst_frame_id,
        } => {
            let before = cel_dirty_rect(doc, *layer_id, *dst_frame_id);
            doc.link_cel(*layer_id, *src_frame_id, *dst_frame_id)?;
            let after = cel_dirty_rect(doc, *layer_id, *dst_frame_id);
            Ok(DirtyRect::union_opt(before, after))
        }
        PixelCommand::UnlinkCel { layer_id, frame_id } => {
            let _ = doc.unlink_cel(*layer_id, *frame_id)?;
            Ok(None)
        }
        PixelCommand::SetCelOpacity {
            layer_id,
            frame_id,
            opacity,
        } => {
            let prev = doc.cel(*layer_id, *frame_id).map(|c| c.opacity);
            doc.set_cel_opacity(*layer_id, *frame_id, *opacity)?;
            if prev == Some(*opacity) {
                Ok(None)
            } else {
                Ok(cel_dirty_rect(doc, *layer_id, *frame_id))
            }
        }
        PixelCommand::TrimCel { layer_id, frame_id } => {
            doc.trim_cel(*layer_id, *frame_id)?;
            Ok(None)
        }
        PixelCommand::AddLayer { name, kind, parent } => {
            let _ = doc.add_layer(name.clone(), *kind, *parent)?;
            Ok(None)
        }
        PixelCommand::RemoveLayer { layer_id } => {
            let dirty = layer_subtree_dirty_rect(doc, *layer_id);
            doc.remove_layer(*layer_id)?;
            Ok(dirty)
        }
        PixelCommand::ReorderLayer {
            layer_id,
            new_parent,
            index,
        } => {
            let dirty = layer_subtree_dirty_rect(doc, *layer_id);
            doc.reorder_layer(*layer_id, *new_parent, *index)?;
            Ok(dirty)
        }
        PixelCommand::SetLayerVisible { layer_id, visible } => {
            let prev = doc.layer(*layer_id).map(|l| l.visible());
            doc.set_layer_visible(*layer_id, *visible)?;
            if prev == Some(*visible) {
                Ok(None)
            } else {
                Ok(layer_subtree_dirty_rect(doc, *layer_id))
            }
        }
        PixelCommand::SetLayerLocked { layer_id, locked } => {
            doc.set_layer_locked(*layer_id, *locked)?;
            Ok(None)
        }
        PixelCommand::SetLayerOpacity { layer_id, opacity } => {
            let prev = doc.layer(*layer_id).map(|l| l.opacity());
            doc.set_layer_opacity(*layer_id, *opacity)?;
            if prev == Some(*opacity) {
                Ok(None)
            } else {
                Ok(layer_subtree_dirty_rect(doc, *layer_id))
            }
        }
        PixelCommand::SetLayerBlendMode {
            layer_id,
            blend_mode,
        } => {
            let prev = doc.layer(*layer_id).map(|l| l.blend_mode());
            doc.set_layer_blend_mode(*layer_id, *blend_mode)?;
            if prev == Some(*blend_mode) {
                Ok(None)
            } else {
                Ok(layer_subtree_dirty_rect(doc, *layer_id))
            }
        }
        PixelCommand::AddFrame { duration_ms } => {
            let _ = doc.add_frame(*duration_ms)?;
            Ok(None)
        }
        PixelCommand::InsertFrame { index, duration_ms } => {
            let _ = doc.insert_frame(*index, *duration_ms)?;
            Ok(None)
        }
        PixelCommand::RemoveFrame { index } => {
            let _ = doc.remove_frame(*index)?;
            Ok(None)
        }
        PixelCommand::ReorderFrame {
            from_index,
            to_index,
        } => {
            doc.reorder_frame(*from_index, *to_index)?;
            Ok(None)
        }
        PixelCommand::SetFrameDuration { index, duration_ms } => {
            doc.set_frame_duration(*index, *duration_ms)?;
            Ok(None)
        }
        PixelCommand::AddTag {
            name,
            from_frame,
            to_frame,
            direction,
        } => {
            doc.add_tag(name.clone(), *from_frame, *to_frame, *direction)?;
            Ok(None)
        }
        PixelCommand::RemoveTag { name } => {
            let _ = doc.remove_tag(name)?;
            Ok(None)
        }
        PixelCommand::SetPalette { palette } => {
            let changed = doc.palette() != palette;
            doc.set_palette(palette.clone())?;
            Ok(changed.then(|| DirtyRect::full_canvas(size)))
        }
        PixelCommand::SetPaletteEntry { index, color } => {
            let prev = doc.palette().entries().get(usize::from(*index)).copied();
            doc.set_palette_entry(*index, *color)?;
            Ok((prev != Some(*color)).then(|| DirtyRect::full_canvas(size)))
        }
        PixelCommand::SetWrap { wrap_x, wrap_y } => {
            let changed = doc.wrap_x() != *wrap_x || doc.wrap_y() != *wrap_y;
            doc.set_wrap(*wrap_x, *wrap_y);
            Ok(changed.then(|| DirtyRect::full_canvas(size)))
        }
        PixelCommand::DrawPencil {
            layer_id,
            frame_id,
            points,
            pixel_perfect,
            fill,
            options,
        } => draw_pencil(
            doc,
            *layer_id,
            *frame_id,
            points,
            *pixel_perfect,
            fill,
            options,
        ),
        PixelCommand::DrawEraser {
            layer_id,
            frame_id,
            points,
            pixel_perfect,
            options,
        } => draw_eraser(doc, *layer_id, *frame_id, points, *pixel_perfect, options),
        PixelCommand::DrawLine {
            layer_id,
            frame_id,
            x0,
            y0,
            x1,
            y1,
            fill,
            options,
        } => draw_line(doc, *layer_id, *frame_id, *x0, *y0, *x1, *y1, fill, options),
        PixelCommand::DrawRect {
            layer_id,
            frame_id,
            x0,
            y0,
            x1,
            y1,
            mode,
            fill,
            options,
        } => draw_rect(
            doc, *layer_id, *frame_id, *x0, *y0, *x1, *y1, *mode, fill, options,
        ),
        PixelCommand::DrawEllipse {
            layer_id,
            frame_id,
            x0,
            y0,
            x1,
            y1,
            mode,
            fill,
            options,
        } => draw_ellipse(
            doc, *layer_id, *frame_id, *x0, *y0, *x1, *y1, *mode, fill, options,
        ),
        PixelCommand::FloodFill {
            layer_id,
            frame_id,
            x,
            y,
            connectivity,
            tolerance,
            fill,
            options,
        } => flood_fill(
            doc,
            *layer_id,
            *frame_id,
            *x,
            *y,
            *connectivity,
            *tolerance,
            fill,
            options,
        ),
        PixelCommand::FlipCel {
            layer_id,
            frame_id,
            axis,
            selection,
        } => flip_cel(doc, *layer_id, *frame_id, *axis, selection.as_ref()),
        PixelCommand::RotateCel90 {
            layer_id,
            frame_id,
            rotation,
            selection,
        } => rotate_cel_90(doc, *layer_id, *frame_id, *rotation, selection.as_ref()),
        PixelCommand::TileOffsetCel {
            layer_id,
            frame_id,
            dx,
            dy,
            selection,
        } => tile_offset_cel(doc, *layer_id, *frame_id, *dx, *dy, selection.as_ref()),
        PixelCommand::PaletteSwap {
            index_a,
            index_b,
            remap_pixels,
        } => palette_swap(doc, *index_a, *index_b, *remap_pixels),
        PixelCommand::PaletteRemap { mapping } => palette_remap(doc, mapping),
        PixelCommand::PaletteQuantize {
            target_palette,
            dither,
        } => palette_quantize(doc, target_palette.clone(), *dither),
    }
}
