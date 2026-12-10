use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::{
    BlendMode, CanvasSize, ColorMode, CoreError, DEFAULT_MAX_CANVAS_DIM, DEFAULT_MAX_FRAMES,
    DEFAULT_MAX_LAYERS, MAX_CANVAS_DIM, MAX_FRAMES, MAX_LAYERS, MAX_TAGS, MIN_CANVAS_DIM, Palette,
    PixelBuffer, PixelValue, Rgba8, Rgba32Buffer, blend_pixel, div255,
};

/// Stable unique identifier for a layer or group within a [`Document`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LayerId(pub u32);

/// Stable unique identifier for a timeline frame within a [`Document`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FrameId(pub u32);

/// Stable unique identifier for shared cel pixel storage (enables linked cels).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CelDataId(pub u32);

/// Hard upper bounds enforced before allocation, aligned with `schemas/v1/pixel.schema.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocumentLimits {
    pub max_width: u16,
    pub max_height: u16,
    pub max_frames: usize,
    pub max_layers: usize,
}

impl Default for DocumentLimits {
    fn default() -> Self {
        Self {
            max_width: DEFAULT_MAX_CANVAS_DIM,
            max_height: DEFAULT_MAX_CANVAS_DIM,
            max_frames: DEFAULT_MAX_FRAMES,
            max_layers: DEFAULT_MAX_LAYERS,
        }
    }
}

impl DocumentLimits {
    /// Maximum limits permitted by `schemas/v1/pixel.schema.json`.
    pub const fn strict_max() -> Self {
        Self {
            max_width: MAX_CANVAS_DIM,
            max_height: MAX_CANVAS_DIM,
            max_frames: MAX_FRAMES,
            max_layers: MAX_LAYERS,
        }
    }

    /// Construct validated limits clamped within schema hard ceilings.
    pub const fn new(
        max_width: u16,
        max_height: u16,
        max_frames: usize,
        max_layers: usize,
    ) -> Result<Self, CoreError> {
        if max_width < MIN_CANVAS_DIM || max_width > MAX_CANVAS_DIM {
            return Err(CoreError::LimitExceeded {
                kind: "max_width",
                limit: MAX_CANVAS_DIM as usize,
                requested: max_width as usize,
            });
        }
        if max_height < MIN_CANVAS_DIM || max_height > MAX_CANVAS_DIM {
            return Err(CoreError::LimitExceeded {
                kind: "max_height",
                limit: MAX_CANVAS_DIM as usize,
                requested: max_height as usize,
            });
        }
        if max_frames == 0 || max_frames > MAX_FRAMES {
            return Err(CoreError::LimitExceeded {
                kind: "max_frames",
                limit: MAX_FRAMES,
                requested: max_frames,
            });
        }
        if max_layers == 0 || max_layers > MAX_LAYERS {
            return Err(CoreError::LimitExceeded {
                kind: "max_layers",
                limit: MAX_LAYERS,
                requested: max_layers,
            });
        }
        Ok(Self {
            max_width,
            max_height,
            max_frames,
            max_layers,
        })
    }
}

/// Discriminator between drawable image layers and hierarchical layer groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerKind {
    Image,
    Group,
}

/// Node in the hierarchical layer/group tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layer {
    id: LayerId,
    name: String,
    kind: LayerKind,
    parent: Option<LayerId>,
    visible: bool,
    locked: bool,
    opacity: u8,
    blend_mode: BlendMode,
    children: Vec<LayerId>,
}

impl Layer {
    pub const fn id(&self) -> LayerId {
        self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub const fn kind(&self) -> LayerKind {
        self.kind
    }

    pub const fn parent(&self) -> Option<LayerId> {
        self.parent
    }

    pub const fn visible(&self) -> bool {
        self.visible
    }

    pub const fn locked(&self) -> bool {
        self.locked
    }

    pub const fn opacity(&self) -> u8 {
        self.opacity
    }

    pub const fn blend_mode(&self) -> BlendMode {
        self.blend_mode
    }

    pub fn children(&self) -> &[LayerId] {
        &self.children
    }
}

/// Sparse cel placement on `(LayerId, FrameId)` referencing shared [`CelDataId`] pixel storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cel {
    pub x: i32,
    pub y: i32,
    pub opacity: u8,
    pub data_id: CelDataId,
}

/// Single frame in the animation timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    pub id: FrameId,
    pub duration_ms: u32,
}

/// Playback direction for a named [`AnimationTag`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagDirection {
    Forward,
    Reverse,
    PingPong,
}

impl TagDirection {
    /// Deterministic ordered frame indices for one cycle of `from_frame..=to_frame`.
    pub(crate) fn frame_sequence(self, from_frame: usize, to_frame: usize) -> Vec<usize> {
        match self {
            TagDirection::Forward => (from_frame..=to_frame).collect(),
            TagDirection::Reverse => (from_frame..=to_frame).rev().collect(),
            TagDirection::PingPong => {
                let mut seq: Vec<usize> = (from_frame..=to_frame).collect();
                if to_frame.saturating_sub(from_frame) > 1 {
                    seq.extend(((from_frame + 1)..to_frame).rev());
                }
                seq
            }
        }
    }
}

/// Named animation range over the frame timeline (`from_frame..=to_frame`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnimationTag {
    pub name: String,
    pub from_frame: usize,
    pub to_frame: usize,
    pub direction: TagDirection,
}

impl AnimationTag {
    /// Deterministic ordered frame indices for one cycle of this tag.
    pub fn frame_sequence(&self) -> Vec<usize> {
        self.direction
            .frame_sequence(self.from_frame, self.to_frame)
    }
}

/// Deterministic zero-float pixel art & animation document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    size: CanvasSize,
    color_mode: ColorMode,
    palette: Palette,
    limits: DocumentLimits,
    wrap_x: bool,
    wrap_y: bool,
    layers: BTreeMap<LayerId, Layer>,
    root_layers: Vec<LayerId>,
    frames: Vec<Frame>,
    cels: BTreeMap<(LayerId, FrameId), Cel>,
    cel_data: BTreeMap<CelDataId, PixelBuffer>,
    tags: Vec<AnimationTag>,
    next_layer_id: u32,
    next_frame_id: u32,
    next_cel_data_id: u32,
}

impl Document {
    /// Create a new document with default [`DocumentLimits`], 1 image layer, and 1 frame (`100 ms`).
    pub fn new(size: CanvasSize, color_mode: ColorMode) -> Result<Self, CoreError> {
        Self::new_with_limits(size, color_mode, DocumentLimits::default())
    }

    /// Create a new document enforcing explicit [`DocumentLimits`].
    pub fn new_with_limits(
        size: CanvasSize,
        color_mode: ColorMode,
        limits: DocumentLimits,
    ) -> Result<Self, CoreError> {
        let limits = DocumentLimits::new(
            limits.max_width,
            limits.max_height,
            limits.max_frames,
            limits.max_layers,
        )?;
        if size.width() > limits.max_width {
            return Err(CoreError::LimitExceeded {
                kind: "canvas_width",
                limit: usize::from(limits.max_width),
                requested: usize::from(size.width()),
            });
        }
        if size.height() > limits.max_height {
            return Err(CoreError::LimitExceeded {
                kind: "canvas_height",
                limit: usize::from(limits.max_height),
                requested: usize::from(size.height()),
            });
        }

        let first_layer_id = LayerId(1);
        let first_frame_id = FrameId(1);
        let mut layers = BTreeMap::new();
        layers.insert(
            first_layer_id,
            Layer {
                id: first_layer_id,
                name: String::from("Layer 1"),
                kind: LayerKind::Image,
                parent: None,
                visible: true,
                locked: false,
                opacity: 255,
                blend_mode: BlendMode::Normal,
                children: Vec::new(),
            },
        );

        Ok(Self {
            size,
            color_mode,
            palette: Palette::default_for_mode(color_mode),
            limits,
            wrap_x: false,
            wrap_y: false,
            layers,
            root_layers: vec![first_layer_id],
            frames: vec![Frame {
                id: first_frame_id,
                duration_ms: 100,
            }],
            cels: BTreeMap::new(),
            cel_data: BTreeMap::new(),
            tags: Vec::new(),
            next_layer_id: 2,
            next_frame_id: 2,
            next_cel_data_id: 1,
        })
    }

    pub const fn size(&self) -> CanvasSize {
        self.size
    }

    pub const fn color_mode(&self) -> ColorMode {
        self.color_mode
    }

    pub const fn limits(&self) -> DocumentLimits {
        self.limits
    }

    pub fn palette(&self) -> &Palette {
        &self.palette
    }

    pub fn set_palette(&mut self, palette: Palette) -> Result<(), CoreError> {
        palette.validate_for_mode(self.color_mode)?;
        self.palette = palette;
        Ok(())
    }

    pub fn set_palette_entry(&mut self, index: u8, color: Rgba8) -> Result<(), CoreError> {
        self.palette.set_entry(self.color_mode, index, color)
    }

    pub(crate) fn palette_mut(&mut self) -> &mut Palette {
        &mut self.palette
    }

    /// Return the mode-appropriate fully transparent pixel value for this document.
    pub fn empty_pixel_value(&self) -> Result<PixelValue, CoreError> {
        match self.color_mode {
            ColorMode::Indexed4 | ColorMode::Indexed8 => Ok(PixelValue::Index(
                self.palette.empty_index(self.color_mode)?,
            )),
            ColorMode::Rgba32 => Ok(PixelValue::Rgba(Rgba8::TRANSPARENT)),
        }
    }

    pub const fn wrap_x(&self) -> bool {
        self.wrap_x
    }

    pub const fn wrap_y(&self) -> bool {
        self.wrap_y
    }

    pub fn set_wrap(&mut self, wrap_x: bool, wrap_y: bool) {
        self.wrap_x = wrap_x;
        self.wrap_y = wrap_y;
    }

    // -------------------------------------------------------------------------
    // Layers & Groups
    // -------------------------------------------------------------------------

    pub fn layer(&self, id: LayerId) -> Option<&Layer> {
        self.layers.get(&id)
    }

    pub fn root_layers(&self) -> &[LayerId] {
        &self.root_layers
    }

    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    pub fn add_layer(
        &mut self,
        name: impl Into<String>,
        kind: LayerKind,
        parent: Option<LayerId>,
    ) -> Result<LayerId, CoreError> {
        if self.layers.len() >= self.limits.max_layers {
            return Err(CoreError::LimitExceeded {
                kind: "layers",
                limit: self.limits.max_layers,
                requested: self.layers.len() + 1,
            });
        }
        if let Some(parent_id) = parent {
            let parent_layer = self
                .layers
                .get(&parent_id)
                .ok_or(CoreError::LayerNotFound(parent_id))?;
            if parent_layer.kind != LayerKind::Group {
                return Err(CoreError::NotAGroup(parent_id));
            }
        }

        let id = LayerId(self.next_layer_id);
        self.next_layer_id = self
            .next_layer_id
            .checked_add(1)
            .ok_or(CoreError::AllocationOverflow)?;

        self.layers.insert(
            id,
            Layer {
                id,
                name: name.into(),
                kind,
                parent,
                visible: true,
                locked: false,
                opacity: 255,
                blend_mode: BlendMode::Normal,
                children: Vec::new(),
            },
        );

        match parent {
            Some(parent_id) => {
                if let Some(parent_layer) = self.layers.get_mut(&parent_id) {
                    parent_layer.children.push(id);
                }
            }
            None => self.root_layers.push(id),
        }

        Ok(id)
    }

    /// Remove a layer (or group and its entire subtree), deleting its cels and reclaiming unreferenced cel data.
    pub fn remove_layer(&mut self, id: LayerId) -> Result<(), CoreError> {
        let parent = self
            .layers
            .get(&id)
            .ok_or(CoreError::LayerNotFound(id))?
            .parent;

        let mut to_remove = Vec::new();
        self.collect_subtree(id, &mut to_remove);

        for &lid in &to_remove {
            if self.is_layer_effectively_locked(lid)? {
                return Err(CoreError::LayerLocked(lid));
            }
        }
        if to_remove.len() >= self.layers.len() {
            return Err(CoreError::CannotDeleteLastLayer);
        }

        match parent {
            Some(parent_id) => {
                if let Some(parent_layer) = self.layers.get_mut(&parent_id) {
                    parent_layer.children.retain(|&c| c != id);
                }
            }
            None => self.root_layers.retain(|&c| c != id),
        }

        let removed_set: BTreeSet<LayerId> = to_remove.iter().copied().collect();
        for lid in to_remove {
            self.layers.remove(&lid);
        }

        self.cels.retain(|(lid, _), _| !removed_set.contains(lid));
        self.gc_cel_data();
        Ok(())
    }

    /// Move `id` under `new_parent` (`None` = root) at sibling position `index`.
    pub fn reorder_layer(
        &mut self,
        id: LayerId,
        new_parent: Option<LayerId>,
        index: usize,
    ) -> Result<(), CoreError> {
        let old_parent = self
            .layers
            .get(&id)
            .ok_or(CoreError::LayerNotFound(id))?
            .parent;

        if let Some(target_parent) = new_parent {
            let parent_layer = self
                .layers
                .get(&target_parent)
                .ok_or(CoreError::LayerNotFound(target_parent))?;
            if parent_layer.kind != LayerKind::Group {
                return Err(CoreError::NotAGroup(target_parent));
            }
            if target_parent == id || self.is_descendant(target_parent, id) {
                return Err(CoreError::CycleDetected {
                    layer: id,
                    new_parent: target_parent,
                });
            }
        }

        let target_len = match new_parent {
            Some(pid) => self
                .layers
                .get(&pid)
                .ok_or(CoreError::LayerNotFound(pid))?
                .children
                .len(),
            None => self.root_layers.len(),
        };

        let max_insert_idx = if new_parent == old_parent {
            target_len.saturating_sub(1)
        } else {
            target_len
        };
        if index > max_insert_idx {
            return Err(CoreError::InvalidIndex {
                index,
                len: max_insert_idx + 1,
            });
        }

        match old_parent {
            Some(pid) => {
                if let Some(p) = self.layers.get_mut(&pid) {
                    p.children.retain(|&c| c != id);
                }
            }
            None => self.root_layers.retain(|&c| c != id),
        }

        match new_parent {
            Some(pid) => {
                if let Some(p) = self.layers.get_mut(&pid) {
                    p.children.insert(index, id);
                }
            }
            None => self.root_layers.insert(index, id),
        }

        if let Some(layer) = self.layers.get_mut(&id) {
            layer.parent = new_parent;
        }
        Ok(())
    }

    pub fn set_layer_visible(&mut self, id: LayerId, visible: bool) -> Result<(), CoreError> {
        let layer = self
            .layers
            .get_mut(&id)
            .ok_or(CoreError::LayerNotFound(id))?;
        layer.visible = visible;
        Ok(())
    }

    pub fn set_layer_locked(&mut self, id: LayerId, locked: bool) -> Result<(), CoreError> {
        let layer = self
            .layers
            .get_mut(&id)
            .ok_or(CoreError::LayerNotFound(id))?;
        layer.locked = locked;
        Ok(())
    }

    pub fn set_layer_opacity(&mut self, id: LayerId, opacity: u8) -> Result<(), CoreError> {
        let layer = self
            .layers
            .get_mut(&id)
            .ok_or(CoreError::LayerNotFound(id))?;
        layer.opacity = opacity;
        Ok(())
    }

    pub fn set_layer_blend_mode(
        &mut self,
        id: LayerId,
        blend_mode: BlendMode,
    ) -> Result<(), CoreError> {
        let layer = self
            .layers
            .get_mut(&id)
            .ok_or(CoreError::LayerNotFound(id))?;
        layer.blend_mode = blend_mode;
        Ok(())
    }

    pub fn rename_layer(&mut self, id: LayerId, name: impl Into<String>) -> Result<(), CoreError> {
        if self.is_layer_effectively_locked(id)? {
            return Err(CoreError::LayerLocked(id));
        }
        let name = name.into();
        let trimmed = name.trim();
        if trimmed.is_empty()
            || trimmed.len() > crate::MAX_LAYER_NAME_LEN
            || trimmed.bytes().any(|b| b == 0)
        {
            return Err(CoreError::InvalidLayerName);
        }
        let layer = self
            .layers
            .get_mut(&id)
            .ok_or(CoreError::LayerNotFound(id))?;
        layer.name = trimmed.into();
        Ok(())
    }

    /// Returns `true` if the layer or any ancestor group is locked.
    pub fn is_layer_effectively_locked(&self, id: LayerId) -> Result<bool, CoreError> {
        let mut cursor = Some(id);
        while let Some(curr) = cursor {
            let layer = self
                .layers
                .get(&curr)
                .ok_or(CoreError::LayerNotFound(curr))?;
            if layer.locked {
                return Ok(true);
            }
            cursor = layer.parent;
        }
        Ok(false)
    }

    fn collect_subtree(&self, id: LayerId, out: &mut Vec<LayerId>) {
        out.push(id);
        if let Some(layer) = self.layers.get(&id) {
            for &child in &layer.children {
                self.collect_subtree(child, out);
            }
        }
    }

    fn is_descendant(&self, candidate: LayerId, ancestor: LayerId) -> bool {
        let mut cursor = self.layers.get(&candidate).and_then(|l| l.parent);
        while let Some(curr) = cursor {
            if curr == ancestor {
                return true;
            }
            cursor = self.layers.get(&curr).and_then(|l| l.parent);
        }
        false
    }

    // -------------------------------------------------------------------------
    // Frames & Animation Tags
    // -------------------------------------------------------------------------

    pub fn frames(&self) -> &[Frame] {
        &self.frames
    }

    pub fn frame_id(&self, frame_index: usize) -> Result<FrameId, CoreError> {
        self.frames
            .get(frame_index)
            .map(|f| f.id)
            .ok_or(CoreError::InvalidIndex {
                index: frame_index,
                len: self.frames.len(),
            })
    }

    pub fn add_frame(&mut self, duration_ms: u32) -> Result<FrameId, CoreError> {
        self.insert_frame(self.frames.len(), duration_ms)
    }

    pub fn insert_frame(&mut self, index: usize, duration_ms: u32) -> Result<FrameId, CoreError> {
        if duration_ms == 0 {
            return Err(CoreError::InvalidFrameDuration);
        }
        if self.frames.len() >= self.limits.max_frames {
            return Err(CoreError::LimitExceeded {
                kind: "frames",
                limit: self.limits.max_frames,
                requested: self.frames.len() + 1,
            });
        }
        if index > self.frames.len() {
            return Err(CoreError::InvalidIndex {
                index,
                len: self.frames.len() + 1,
            });
        }

        let id = FrameId(self.next_frame_id);
        self.next_frame_id = self
            .next_frame_id
            .checked_add(1)
            .ok_or(CoreError::AllocationOverflow)?;

        self.frames.insert(index, Frame { id, duration_ms });

        for tag in &mut self.tags {
            if tag.from_frame >= index {
                tag.from_frame += 1;
                tag.to_frame += 1;
            } else if tag.to_frame >= index {
                tag.to_frame += 1;
            }
        }

        Ok(id)
    }

    pub fn remove_frame(&mut self, index: usize) -> Result<Frame, CoreError> {
        if self.frames.len() <= 1 {
            return Err(CoreError::CannotDeleteLastFrame);
        }
        if index >= self.frames.len() {
            return Err(CoreError::InvalidIndex {
                index,
                len: self.frames.len(),
            });
        }

        let removed = self.frames.remove(index);
        self.cels.retain(|(_, fid), _| *fid != removed.id);
        self.gc_cel_data();

        self.tags.retain_mut(|tag| {
            if tag.to_frame < index {
                true
            } else if tag.from_frame > index {
                tag.from_frame -= 1;
                tag.to_frame -= 1;
                true
            } else if tag.from_frame == index && tag.to_frame == index {
                false
            } else {
                tag.to_frame -= 1;
                true
            }
        });

        Ok(removed)
    }

    pub fn reorder_frame(&mut self, from_index: usize, to_index: usize) -> Result<(), CoreError> {
        let len = self.frames.len();
        if from_index >= len {
            return Err(CoreError::InvalidIndex {
                index: from_index,
                len,
            });
        }
        if to_index >= len {
            return Err(CoreError::InvalidIndex {
                index: to_index,
                len,
            });
        }
        if from_index != to_index {
            let frame = self.frames.remove(from_index);
            self.frames.insert(to_index, frame);
        }
        Ok(())
    }

    pub fn set_frame_duration(
        &mut self,
        frame_index: usize,
        duration_ms: u32,
    ) -> Result<(), CoreError> {
        if duration_ms == 0 {
            return Err(CoreError::InvalidFrameDuration);
        }
        let len = self.frames.len();
        let frame = self
            .frames
            .get_mut(frame_index)
            .ok_or(CoreError::InvalidIndex {
                index: frame_index,
                len,
            })?;
        frame.duration_ms = duration_ms;
        Ok(())
    }

    pub fn tags(&self) -> &[AnimationTag] {
        &self.tags
    }

    pub fn tag(&self, name: &str) -> Option<&AnimationTag> {
        self.tags.iter().find(|t| t.name == name)
    }

    pub fn add_tag(
        &mut self,
        name: impl Into<String>,
        from_frame: usize,
        to_frame: usize,
        direction: TagDirection,
    ) -> Result<(), CoreError> {
        let name = name.into();
        if name.trim().is_empty() {
            return Err(CoreError::InvalidTagName);
        }
        if self.tags.len() >= MAX_TAGS {
            return Err(CoreError::LimitExceeded {
                kind: "tags",
                limit: MAX_TAGS,
                requested: self.tags.len() + 1,
            });
        }
        if self.tags.iter().any(|t| t.name == name) {
            return Err(CoreError::DuplicateTagName);
        }
        if from_frame > to_frame || to_frame >= self.frames.len() {
            return Err(CoreError::InvalidTagRange {
                from_frame,
                to_frame,
                frame_count: self.frames.len(),
            });
        }
        self.tags.push(AnimationTag {
            name,
            from_frame,
            to_frame,
            direction,
        });
        Ok(())
    }

    pub fn remove_tag(&mut self, name: &str) -> Result<AnimationTag, CoreError> {
        let pos = self
            .tags
            .iter()
            .position(|t| t.name == name)
            .ok_or(CoreError::TagNotFound)?;
        Ok(self.tags.remove(pos))
    }

    // -------------------------------------------------------------------------
    // Sparse & Linked Cels
    // -------------------------------------------------------------------------

    pub fn cel(&self, layer_id: LayerId, frame_id: FrameId) -> Option<&Cel> {
        self.cels.get(&(layer_id, frame_id))
    }

    pub fn cel_buffer(&self, data_id: CelDataId) -> Option<&PixelBuffer> {
        self.cel_data.get(&data_id)
    }

    pub fn cel_ref_count(&self, data_id: CelDataId) -> usize {
        self.cels.values().filter(|c| c.data_id == data_id).count()
    }

    /// Read the pixel at canvas coordinates `(x, y)` on `(layer_id, frame_id)`, respecting
    /// `wrap_x`/`wrap_y`. Empty cel regions return the mode-appropriate transparent pixel.
    pub fn get_pixel(
        &self,
        layer_id: LayerId,
        frame_id: FrameId,
        x: i32,
        y: i32,
    ) -> Result<PixelValue, CoreError> {
        let layer = self
            .layers
            .get(&layer_id)
            .ok_or(CoreError::LayerNotFound(layer_id))?;
        if layer.kind != LayerKind::Image {
            return Err(CoreError::CannotHaveCelOnGroup(layer_id));
        }
        self.ensure_frame_exists(frame_id)?;
        let (sx, sy) = self.resolve_coords(x, y)?;

        let Some(cel) = self.cels.get(&(layer_id, frame_id)) else {
            return self.empty_pixel_value();
        };
        let Some(buf) = self.cel_data.get(&cel.data_id) else {
            return self.empty_pixel_value();
        };

        let min_x = cel.x;
        let min_y = cel.y;
        let max_x = min_x
            .checked_add(i32::from(buf.width()) - 1)
            .ok_or(CoreError::AllocationOverflow)?;
        let max_y = min_y
            .checked_add(i32::from(buf.height()) - 1)
            .ok_or(CoreError::AllocationOverflow)?;

        let lx_i32 = if self.wrap_x {
            let cw = i32::from(self.size.width());
            let rel = (sx - min_x).rem_euclid(cw);
            if rel < i32::from(buf.width()) {
                rel
            } else {
                return self.empty_pixel_value();
            }
        } else if sx >= min_x && sx <= max_x {
            sx - min_x
        } else {
            return self.empty_pixel_value();
        };

        let ly_i32 = if self.wrap_y {
            let ch = i32::from(self.size.height());
            let rel = (sy - min_y).rem_euclid(ch);
            if rel < i32::from(buf.height()) {
                rel
            } else {
                return self.empty_pixel_value();
            }
        } else if sy >= min_y && sy <= max_y {
            sy - min_y
        } else {
            return self.empty_pixel_value();
        };

        buf.get_pixel(lx_i32 as u16, ly_i32 as u16)
    }

    /// Resolve a signed coordinate respecting `wrap_x`/`wrap_y`, returning canvas `(u16, u16)`.
    pub(crate) fn resolve_canvas_point(&self, x: i64, y: i64) -> Result<(u16, u16), CoreError> {
        let cw = i64::from(self.size.width());
        let ch = i64::from(self.size.height());
        let rx = if self.wrap_x {
            x.rem_euclid(cw)
        } else if x >= 0 && x < cw {
            x
        } else {
            return Err(CoreError::OutOfBounds {
                x: x.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
                y: y.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            });
        };
        let ry = if self.wrap_y {
            y.rem_euclid(ch)
        } else if y >= 0 && y < ch {
            y
        } else {
            return Err(CoreError::OutOfBounds {
                x: x.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
                y: y.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            });
        };
        Ok((rx as u16, ry as u16))
    }

    /// Pre-allocate or expand a cel's backing buffer once to cover `[min_x..=max_x, min_y..=max_y]`,
    /// avoiding repeated per-pixel reallocations during bulk shape/fill/transform writes.
    pub(crate) fn ensure_cel_bounds(
        &mut self,
        layer_id: LayerId,
        frame_id: FrameId,
        min_x: u16,
        min_y: u16,
        max_x: u16,
        max_y: u16,
    ) -> Result<(), CoreError> {
        if min_x > max_x
            || min_y > max_y
            || max_x >= self.size.width()
            || max_y >= self.size.height()
        {
            return Ok(());
        }
        let target_min_x = i32::from(min_x);
        let target_min_y = i32::from(min_y);
        let target_max_x = i32::from(max_x);
        let target_max_y = i32::from(max_y);

        let Some(existing_cel) = self.cels.get(&(layer_id, frame_id)).copied() else {
            let w = max_x - min_x + 1;
            let h = max_y - min_y + 1;
            let buf = PixelBuffer::new_empty(self.color_mode, w, h, &self.palette)?;
            let data_id = self.alloc_cel_data(buf)?;
            self.cels.insert(
                (layer_id, frame_id),
                Cel {
                    x: target_min_x,
                    y: target_min_y,
                    opacity: 255,
                    data_id,
                },
            );
            return Ok(());
        };

        let data_id = existing_cel.data_id;
        let (cur_w, cur_h) = match self.cel_data.get(&data_id) {
            Some(buf) => (buf.width(), buf.height()),
            None => return Ok(()),
        };
        let cur_min_x = existing_cel.x;
        let cur_min_y = existing_cel.y;
        let Some(cur_max_x) = cur_min_x.checked_add(i32::from(cur_w) - 1) else {
            return Ok(());
        };
        let Some(cur_max_y) = cur_min_y.checked_add(i32::from(cur_h) - 1) else {
            return Ok(());
        };

        let new_min_x = cur_min_x.min(target_min_x);
        let new_min_y = cur_min_y.min(target_min_y);
        let new_max_x = cur_max_x.max(target_max_x);
        let new_max_y = cur_max_y.max(target_max_y);
        if new_min_x == cur_min_x
            && new_min_y == cur_min_y
            && new_max_x == cur_max_x
            && new_max_y == cur_max_y
        {
            return Ok(());
        }

        let Some(new_w_i32) = new_max_x
            .checked_sub(new_min_x)
            .and_then(|d| d.checked_add(1))
        else {
            return Ok(());
        };
        let Some(new_h_i32) = new_max_y
            .checked_sub(new_min_y)
            .and_then(|d| d.checked_add(1))
        else {
            return Ok(());
        };
        if new_w_i32 <= 0
            || new_h_i32 <= 0
            || new_w_i32 > i32::from(self.limits.max_width)
            || new_h_i32 > i32::from(self.limits.max_height)
        {
            return Ok(());
        }

        let off_x = (cur_min_x - new_min_x) as u16;
        let off_y = (cur_min_y - new_min_y) as u16;
        let dx = i32::from(off_x);
        let dy = i32::from(off_y);
        if off_x != 0 || off_y != 0 {
            for cel in self.cels.values() {
                if cel.data_id == data_id
                    && (cel.x.checked_sub(dx).is_none() || cel.y.checked_sub(dy).is_none())
                {
                    return Ok(());
                }
            }
        }

        let expanded = {
            let Some(buf) = self.cel_data.get(&data_id) else {
                return Ok(());
            };
            buf.blit_into_expanded(
                new_w_i32 as u16,
                new_h_i32 as u16,
                off_x,
                off_y,
                &self.palette,
            )?
        };
        self.cel_data.insert(data_id, expanded);
        if off_x != 0 || off_y != 0 {
            for cel in self.cels.values_mut() {
                if cel.data_id == data_id {
                    cel.x -= dx;
                    cel.y -= dy;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn validate_writable_cel(
        &self,
        layer_id: LayerId,
        frame_id: FrameId,
    ) -> Result<(), CoreError> {
        self.ensure_writable_image_layer(layer_id)?;
        self.ensure_frame_exists(frame_id)
    }

    pub(crate) fn cel_data_entries_mut(
        &mut self,
    ) -> impl Iterator<Item = (&CelDataId, &mut PixelBuffer)> {
        self.cel_data.iter_mut()
    }

    pub(crate) fn cel_origins(&self) -> BTreeMap<CelDataId, (i32, i32)> {
        let mut origins = BTreeMap::new();
        for cel in self.cels.values() {
            origins.entry(cel.data_id).or_insert((cel.x, cel.y));
        }
        origins
    }

    /// Replace or insert a cel, automatically trimming it to its minimal non-empty bounding box.
    ///
    /// If `buffer` contains only empty/transparent pixels, any existing cel at `(layer_id, frame_id)`
    /// is removed and `Ok(None)` is returned.
    pub fn put_cel(
        &mut self,
        layer_id: LayerId,
        frame_id: FrameId,
        x: i32,
        y: i32,
        buffer: PixelBuffer,
    ) -> Result<Option<CelDataId>, CoreError> {
        self.ensure_writable_image_layer(layer_id)?;
        self.ensure_frame_exists(frame_id)?;
        if buffer.color_mode() != self.color_mode {
            return Err(CoreError::ColorModeMismatch {
                expected: self.color_mode,
                actual: buffer.color_mode(),
            });
        }
        if buffer.width() > self.limits.max_width {
            return Err(CoreError::LimitExceeded {
                kind: "cel_width",
                limit: usize::from(self.limits.max_width),
                requested: usize::from(buffer.width()),
            });
        }
        if buffer.height() > self.limits.max_height {
            return Err(CoreError::LimitExceeded {
                kind: "cel_height",
                limit: usize::from(self.limits.max_height),
                requested: usize::from(buffer.height()),
            });
        }

        let Some((min_x, min_y, rw, rh)) = buffer.non_empty_bounds(&self.palette) else {
            self.cels.remove(&(layer_id, frame_id));
            self.gc_cel_data();
            return Ok(None);
        };

        let trimmed_x = x
            .checked_add(i32::from(min_x))
            .ok_or(CoreError::AllocationOverflow)?;
        let trimmed_y = y
            .checked_add(i32::from(min_y))
            .ok_or(CoreError::AllocationOverflow)?;
        // Ensure right/bottom edge fits in i32 so subsequent trim/expand shifts cannot overflow.
        trimmed_x
            .checked_add(i32::from(rw) - 1)
            .ok_or(CoreError::AllocationOverflow)?;
        trimmed_y
            .checked_add(i32::from(rh) - 1)
            .ok_or(CoreError::AllocationOverflow)?;
        let trimmed_buf =
            if min_x == 0 && min_y == 0 && rw == buffer.width() && rh == buffer.height() {
                buffer
            } else {
                buffer.extract_subrect(min_x, min_y, rw, rh, &self.palette)?
            };

        let data_id = self.alloc_cel_data(trimmed_buf)?;
        self.cels.insert(
            (layer_id, frame_id),
            Cel {
                x: trimmed_x,
                y: trimmed_y,
                opacity: 255,
                data_id,
            },
        );
        self.gc_cel_data();
        Ok(Some(data_id))
    }

    /// Write a single pixel into `(layer_id, frame_id)` at canvas coordinates `(x, y)`.
    ///
    /// Respects `wrap_x`/`wrap_y`, minimally expands sparse cel storage, and propagates edits
    /// across all linked cels sharing the same `CelDataId`.
    pub fn set_pixel(
        &mut self,
        layer_id: LayerId,
        frame_id: FrameId,
        x: i32,
        y: i32,
        value: PixelValue,
    ) -> Result<(), CoreError> {
        self.ensure_writable_image_layer(layer_id)?;
        self.ensure_frame_exists(frame_id)?;
        self.validate_pixel_value(value)?;

        let (mut px, mut py) = self.resolve_coords(x, y)?;
        let is_empty = self.is_value_empty(value);

        let Some(existing_cel) = self.cels.get(&(layer_id, frame_id)).copied() else {
            if is_empty {
                return Ok(());
            }
            let mut buf = PixelBuffer::new_empty(self.color_mode, 1, 1, &self.palette)?;
            buf.set_pixel(0, 0, value)?;
            let data_id = self.alloc_cel_data(buf)?;
            self.cels.insert(
                (layer_id, frame_id),
                Cel {
                    x: px,
                    y: py,
                    opacity: 255,
                    data_id,
                },
            );
            return Ok(());
        };

        let data_id = existing_cel.data_id;
        let (cur_w, cur_h) = {
            let buf = self.cel_data.get(&data_id).ok_or(CoreError::CelNotFound {
                layer: layer_id,
                frame: frame_id,
            })?;
            (buf.width(), buf.height())
        };

        let cur_min_x = existing_cel.x;
        let cur_min_y = existing_cel.y;
        let cur_max_x = cur_min_x
            .checked_add(i32::from(cur_w) - 1)
            .ok_or(CoreError::AllocationOverflow)?;
        let cur_max_y = cur_min_y
            .checked_add(i32::from(cur_h) - 1)
            .ok_or(CoreError::AllocationOverflow)?;

        // If wrap is enabled and a cel has an off-canvas alias for `(px, py)`, reuse that slot
        // instead of expanding past canvas bounds and double-compositing.
        if self.wrap_x {
            let cw = i32::from(self.size.width());
            if px < cur_min_x || px > cur_max_x {
                if px - cw >= cur_min_x && px - cw <= cur_max_x {
                    px -= cw;
                } else if px + cw >= cur_min_x && px + cw <= cur_max_x {
                    px += cw;
                }
            }
        }
        if self.wrap_y {
            let ch = i32::from(self.size.height());
            if py < cur_min_y || py > cur_max_y {
                if py - ch >= cur_min_y && py - ch <= cur_max_y {
                    py -= ch;
                } else if py + ch >= cur_min_y && py + ch <= cur_max_y {
                    py += ch;
                }
            }
        }

        let inside = px >= cur_min_x && px <= cur_max_x && py >= cur_min_y && py <= cur_max_y;
        if inside {
            let lx = (px - cur_min_x) as u16;
            let ly = (py - cur_min_y) as u16;
            if let Some(buf) = self.cel_data.get_mut(&data_id) {
                buf.set_pixel(lx, ly, value)?;
            }
            return Ok(());
        }

        if is_empty {
            return Ok(());
        }

        let new_min_x = cur_min_x.min(px);
        let new_min_y = cur_min_y.min(py);
        let new_max_x = cur_max_x.max(px);
        let new_max_y = cur_max_y.max(py);

        let new_w_i32 = new_max_x
            .checked_sub(new_min_x)
            .and_then(|d| d.checked_add(1))
            .ok_or(CoreError::AllocationOverflow)?;
        let new_h_i32 = new_max_y
            .checked_sub(new_min_y)
            .and_then(|d| d.checked_add(1))
            .ok_or(CoreError::AllocationOverflow)?;

        if new_w_i32 <= 0
            || new_h_i32 <= 0
            || new_w_i32 > i32::from(self.limits.max_width)
            || new_h_i32 > i32::from(self.limits.max_height)
        {
            return Err(CoreError::LimitExceeded {
                kind: "cel_dimension",
                limit: usize::from(self.limits.max_width.max(self.limits.max_height)),
                requested: new_w_i32.max(new_h_i32).max(0) as usize,
            });
        }

        let off_x = (cur_min_x - new_min_x) as u16;
        let off_y = (cur_min_y - new_min_y) as u16;
        let dx = i32::from(off_x);
        let dy = i32::from(off_y);

        // Pre-validate origin shifts on all linked cels before mutating cel_data.
        if off_x != 0 || off_y != 0 {
            for cel in self.cels.values() {
                if cel.data_id == data_id {
                    cel.x.checked_sub(dx).ok_or(CoreError::AllocationOverflow)?;
                    cel.y.checked_sub(dy).ok_or(CoreError::AllocationOverflow)?;
                }
            }
        }

        let expanded = {
            let buf = self.cel_data.get(&data_id).ok_or(CoreError::CelNotFound {
                layer: layer_id,
                frame: frame_id,
            })?;
            let mut next = buf.blit_into_expanded(
                new_w_i32 as u16,
                new_h_i32 as u16,
                off_x,
                off_y,
                &self.palette,
            )?;
            next.set_pixel((px - new_min_x) as u16, (py - new_min_y) as u16, value)?;
            next
        };

        self.cel_data.insert(data_id, expanded);

        // Keep all cels linked to `data_id` aligned with the expanded origin.
        if off_x != 0 || off_y != 0 {
            for cel in self.cels.values_mut() {
                if cel.data_id == data_id {
                    cel.x -= dx;
                    cel.y -= dy;
                }
            }
        }

        Ok(())
    }

    /// Shrink a cel (and any cels linked to the same `CelDataId`) to its minimal non-empty bounding box.
    pub fn trim_cel(&mut self, layer_id: LayerId, frame_id: FrameId) -> Result<(), CoreError> {
        self.ensure_writable_image_layer(layer_id)?;
        let cel = self
            .cels
            .get(&(layer_id, frame_id))
            .copied()
            .ok_or(CoreError::CelNotFound {
                layer: layer_id,
                frame: frame_id,
            })?;
        let data_id = cel.data_id;
        let bounds = self
            .cel_data
            .get(&data_id)
            .ok_or(CoreError::CelNotFound {
                layer: layer_id,
                frame: frame_id,
            })?
            .non_empty_bounds(&self.palette);

        let Some((min_x, min_y, rw, rh)) = bounds else {
            self.cels.retain(|_, c| c.data_id != data_id);
            self.cel_data.remove(&data_id);
            return Ok(());
        };

        let needs_trim = {
            let buf = &self.cel_data[&data_id];
            min_x != 0 || min_y != 0 || rw != buf.width() || rh != buf.height()
        };
        if needs_trim {
            let dx = i32::from(min_x);
            let dy = i32::from(min_y);
            if min_x != 0 || min_y != 0 {
                for c in self.cels.values() {
                    if c.data_id == data_id {
                        c.x.checked_add(dx).ok_or(CoreError::AllocationOverflow)?;
                        c.y.checked_add(dy).ok_or(CoreError::AllocationOverflow)?;
                    }
                }
            }
            let trimmed =
                self.cel_data[&data_id].extract_subrect(min_x, min_y, rw, rh, &self.palette)?;
            self.cel_data.insert(data_id, trimmed);
            if min_x != 0 || min_y != 0 {
                for c in self.cels.values_mut() {
                    if c.data_id == data_id {
                        c.x += dx;
                        c.y += dy;
                    }
                }
            }
        }
        Ok(())
    }

    /// Link `(layer_id, target_frame_id)` to share pixel storage with `(layer_id, source_frame_id)`.
    pub fn link_cel(
        &mut self,
        layer_id: LayerId,
        source_frame_id: FrameId,
        target_frame_id: FrameId,
    ) -> Result<CelDataId, CoreError> {
        self.ensure_writable_image_layer(layer_id)?;
        self.ensure_frame_exists(source_frame_id)?;
        self.ensure_frame_exists(target_frame_id)?;

        let src =
            self.cels
                .get(&(layer_id, source_frame_id))
                .copied()
                .ok_or(CoreError::CelNotFound {
                    layer: layer_id,
                    frame: source_frame_id,
                })?;

        self.cels.insert((layer_id, target_frame_id), src);
        self.gc_cel_data();
        Ok(src.data_id)
    }

    /// Decouple a linked cel into its own independent `CelDataId`.
    pub fn unlink_cel(
        &mut self,
        layer_id: LayerId,
        frame_id: FrameId,
    ) -> Result<CelDataId, CoreError> {
        self.ensure_writable_image_layer(layer_id)?;
        let cel = self
            .cels
            .get(&(layer_id, frame_id))
            .copied()
            .ok_or(CoreError::CelNotFound {
                layer: layer_id,
                frame: frame_id,
            })?;

        if self.cel_ref_count(cel.data_id) <= 1 {
            return Ok(cel.data_id);
        }

        let cloned = self
            .cel_data
            .get(&cel.data_id)
            .ok_or(CoreError::CelNotFound {
                layer: layer_id,
                frame: frame_id,
            })?
            .clone();
        let new_data_id = self.alloc_cel_data(cloned)?;
        if let Some(slot) = self.cels.get_mut(&(layer_id, frame_id)) {
            slot.data_id = new_data_id;
        }
        Ok(new_data_id)
    }

    pub fn set_cel_opacity(
        &mut self,
        layer_id: LayerId,
        frame_id: FrameId,
        opacity: u8,
    ) -> Result<(), CoreError> {
        self.ensure_writable_image_layer(layer_id)?;
        let cel = self
            .cels
            .get_mut(&(layer_id, frame_id))
            .ok_or(CoreError::CelNotFound {
                layer: layer_id,
                frame: frame_id,
            })?;
        cel.opacity = opacity;
        Ok(())
    }

    pub fn remove_cel(&mut self, layer_id: LayerId, frame_id: FrameId) -> Result<(), CoreError> {
        self.ensure_writable_image_layer(layer_id)?;
        self.cels.remove(&(layer_id, frame_id));
        self.gc_cel_data();
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Compositing & Hashing
    // -------------------------------------------------------------------------

    /// Composite all visible layers/groups at `frame_index` into a deterministic `Rgba32Buffer`.
    pub fn composite_frame(&self, frame_index: usize) -> Result<Rgba32Buffer, CoreError> {
        let frame_id = self.frame_id(frame_index)?;
        let mut out =
            Rgba32Buffer::new_filled(self.size.width(), self.size.height(), Rgba8::TRANSPARENT)?;
        self.composite_layer_list(&self.root_layers, frame_id, &mut out)?;
        Ok(out)
    }

    /// Composite `frame_index` and compute its deterministic cross-target BLAKE3 hash.
    pub fn composite_frame_hash(&self, frame_index: usize) -> Result<[u8; 32], CoreError> {
        Ok(self.composite_frame(frame_index)?.blake3_hash())
    }

    /// Composite all frames in the named [`AnimationTag`] in playback order.
    pub fn composite_tag_frames(&self, tag_name: &str) -> Result<Vec<Rgba32Buffer>, CoreError> {
        let tag = self.tag(tag_name).ok_or(CoreError::TagNotFound)?;
        let seq = tag.frame_sequence();
        let mut frames = Vec::with_capacity(seq.len());
        for frame_idx in seq {
            frames.push(self.composite_frame(frame_idx)?);
        }
        Ok(frames)
    }

    fn composite_layer_list(
        &self,
        layer_ids: &[LayerId],
        frame_id: FrameId,
        target: &mut Rgba32Buffer,
    ) -> Result<(), CoreError> {
        for &layer_id in layer_ids {
            let layer = self
                .layers
                .get(&layer_id)
                .ok_or(CoreError::LayerNotFound(layer_id))?;
            if !layer.visible || layer.opacity == 0 {
                continue;
            }

            match layer.kind {
                LayerKind::Image => {
                    if let Some(cel) = self.cels.get(&(layer_id, frame_id)) {
                        if cel.opacity == 0 {
                            continue;
                        }
                        if let Some(buf) = self.cel_data.get(&cel.data_id) {
                            let effective_opacity =
                                div255(u32::from(layer.opacity) * u32::from(cel.opacity));
                            if effective_opacity > 0 {
                                self.composite_cel(
                                    cel,
                                    buf,
                                    layer.blend_mode,
                                    effective_opacity,
                                    target,
                                )?;
                            }
                        }
                    }
                }
                LayerKind::Group => {
                    if layer.children.is_empty() {
                        continue;
                    }
                    let mut group_buf = Rgba32Buffer::new_filled(
                        self.size.width(),
                        self.size.height(),
                        Rgba8::TRANSPARENT,
                    )?;
                    self.composite_layer_list(&layer.children, frame_id, &mut group_buf)?;
                    composite_rgba_buffer(&group_buf, layer.blend_mode, layer.opacity, target)?;
                }
            }
        }
        Ok(())
    }

    fn composite_cel(
        &self,
        cel: &Cel,
        buf: &PixelBuffer,
        mode: BlendMode,
        opacity: u8,
        target: &mut Rgba32Buffer,
    ) -> Result<(), CoreError> {
        let cw = i32::from(self.size.width());
        let ch = i32::from(self.size.height());

        for ly in 0..buf.height() {
            let cy = match cel.y.checked_add(i32::from(ly)) {
                Some(v) => v,
                None => continue,
            };
            let ty = if self.wrap_y {
                cy.rem_euclid(ch) as u16
            } else if cy < 0 || cy >= ch {
                continue;
            } else {
                cy as u16
            };

            for lx in 0..buf.width() {
                let cx = match cel.x.checked_add(i32::from(lx)) {
                    Some(v) => v,
                    None => continue,
                };
                let tx = if self.wrap_x {
                    cx.rem_euclid(cw) as u16
                } else if cx < 0 || cx >= cw {
                    continue;
                } else {
                    cx as u16
                };

                let src = buf.resolve_rgba(lx, ly, &self.palette)?;
                if src.is_transparent() {
                    continue;
                }
                let dst = target.get(tx, ty)?;
                let blended = blend_pixel(mode, dst, src, opacity);
                target.set(tx, ty, blended)?;
            }
        }
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Invariant Self-Check (Tier 4 Fuzzing & Safety Verification)
    // -------------------------------------------------------------------------

    /// Verify all structural invariants of the document (tree acyclicity, referential integrity,
    /// zero orphaned cel data, valid tag ranges, and bounded counts).
    pub fn validate_invariants(&self) -> Result<(), CoreError> {
        if self.frames.is_empty() || self.frames.len() > self.limits.max_frames {
            return Err(CoreError::LimitExceeded {
                kind: "frames",
                limit: self.limits.max_frames,
                requested: self.frames.len(),
            });
        }
        if self.layers.len() > self.limits.max_layers {
            return Err(CoreError::LimitExceeded {
                kind: "layers",
                limit: self.limits.max_layers,
                requested: self.layers.len(),
            });
        }

        // Verify every layer is reachable exactly once from root_layers with matching parent links.
        let mut visited = BTreeSet::new();
        let mut stack: Vec<(LayerId, Option<LayerId>)> =
            self.root_layers.iter().map(|&id| (id, None)).collect();
        while let Some((lid, expected_parent)) = stack.pop() {
            if !visited.insert(lid) {
                return Err(CoreError::CycleDetected {
                    layer: lid,
                    new_parent: expected_parent.unwrap_or(lid),
                });
            }
            let layer = self.layers.get(&lid).ok_or(CoreError::LayerNotFound(lid))?;
            if layer.parent != expected_parent {
                return Err(CoreError::LayerNotFound(lid));
            }
            if layer.kind == LayerKind::Image && !layer.children.is_empty() {
                return Err(CoreError::NotAGroup(lid));
            }
            for &child in &layer.children {
                stack.push((child, Some(lid)));
            }
        }
        if visited.len() != self.layers.len() {
            return Err(CoreError::LayerNotFound(LayerId(0)));
        }

        // Verify all cels reference valid image layers, valid frames, and existing cel_data.
        let frame_ids: BTreeSet<FrameId> = self.frames.iter().map(|f| f.id).collect();
        let mut referenced_data = BTreeSet::new();
        for (&(lid, fid), cel) in &self.cels {
            let layer = self.layers.get(&lid).ok_or(CoreError::LayerNotFound(lid))?;
            if layer.kind != LayerKind::Image {
                return Err(CoreError::CannotHaveCelOnGroup(lid));
            }
            if !frame_ids.contains(&fid) {
                return Err(CoreError::FrameNotFound(fid));
            }
            if !self.cel_data.contains_key(&cel.data_id) {
                return Err(CoreError::CelNotFound {
                    layer: lid,
                    frame: fid,
                });
            }
            referenced_data.insert(cel.data_id);
        }

        // Zero orphaned CelData buffers.
        if referenced_data.len() != self.cel_data.len() {
            return Err(CoreError::AllocationOverflow);
        }

        // All tags stay within frame bounds.
        for tag in &self.tags {
            if tag.from_frame > tag.to_frame || tag.to_frame >= self.frames.len() {
                return Err(CoreError::InvalidTagRange {
                    from_frame: tag.from_frame,
                    to_frame: tag.to_frame,
                    frame_count: self.frames.len(),
                });
            }
        }

        Ok(())
    }

    // -------------------------------------------------------------------------
    // Internal Helpers
    // -------------------------------------------------------------------------

    fn ensure_writable_image_layer(&self, layer_id: LayerId) -> Result<(), CoreError> {
        let layer = self
            .layers
            .get(&layer_id)
            .ok_or(CoreError::LayerNotFound(layer_id))?;
        if layer.kind != LayerKind::Image {
            return Err(CoreError::CannotHaveCelOnGroup(layer_id));
        }
        if self.is_layer_effectively_locked(layer_id)? {
            return Err(CoreError::LayerLocked(layer_id));
        }
        Ok(())
    }

    fn ensure_frame_exists(&self, frame_id: FrameId) -> Result<(), CoreError> {
        if self.frames.iter().any(|f| f.id == frame_id) {
            Ok(())
        } else {
            Err(CoreError::FrameNotFound(frame_id))
        }
    }

    pub(crate) fn validate_pixel_value(&self, value: PixelValue) -> Result<(), CoreError> {
        match (self.color_mode, value) {
            (ColorMode::Indexed4, PixelValue::Index(idx)) => {
                if usize::from(idx) >= crate::MAX_PALETTE_INDEXED4 {
                    Err(CoreError::InvalidPaletteIndex {
                        index: idx,
                        max_entries: crate::MAX_PALETTE_INDEXED4,
                    })
                } else {
                    Ok(())
                }
            }
            (ColorMode::Indexed8, PixelValue::Index(_)) => Ok(()),
            (ColorMode::Rgba32, PixelValue::Rgba(_)) => Ok(()),
            (expected, PixelValue::Index(_)) => Err(CoreError::ColorModeMismatch {
                expected,
                actual: ColorMode::Indexed8,
            }),
            (expected, PixelValue::Rgba(_)) => Err(CoreError::ColorModeMismatch {
                expected,
                actual: ColorMode::Rgba32,
            }),
        }
    }

    fn is_value_empty(&self, value: PixelValue) -> bool {
        match value {
            PixelValue::Index(idx) => self.palette.is_transparent_index(idx),
            PixelValue::Rgba(rgba) => rgba.is_transparent(),
        }
    }

    fn resolve_coords(&self, x: i32, y: i32) -> Result<(i32, i32), CoreError> {
        let w = i32::from(self.size.width());
        let h = i32::from(self.size.height());
        let rx = if self.wrap_x {
            x.rem_euclid(w)
        } else if x < 0 || x >= w {
            return Err(CoreError::OutOfBounds { x, y });
        } else {
            x
        };
        let ry = if self.wrap_y {
            y.rem_euclid(h)
        } else if y < 0 || y >= h {
            return Err(CoreError::OutOfBounds { x, y });
        } else {
            y
        };
        Ok((rx, ry))
    }

    fn alloc_cel_data(&mut self, buf: PixelBuffer) -> Result<CelDataId, CoreError> {
        let id = CelDataId(self.next_cel_data_id);
        self.next_cel_data_id = self
            .next_cel_data_id
            .checked_add(1)
            .ok_or(CoreError::AllocationOverflow)?;
        self.cel_data.insert(id, buf);
        Ok(id)
    }

    fn gc_cel_data(&mut self) {
        let live: BTreeSet<CelDataId> = self.cels.values().map(|c| c.data_id).collect();
        self.cel_data.retain(|id, _| live.contains(id));
    }
}

fn composite_rgba_buffer(
    src_buf: &Rgba32Buffer,
    mode: BlendMode,
    opacity: u8,
    target: &mut Rgba32Buffer,
) -> Result<(), CoreError> {
    for y in 0..src_buf.height() {
        for x in 0..src_buf.width() {
            let src = src_buf.get(x, y)?;
            if src.is_transparent() {
                continue;
            }
            let dst = target.get(x, y)?;
            let blended = blend_pixel(mode, dst, src, opacity);
            target.set(x, y, blended)?;
        }
    }
    Ok(())
}
