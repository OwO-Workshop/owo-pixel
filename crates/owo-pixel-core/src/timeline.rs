use alloc::string::String;
use alloc::vec::Vec;

use crate::{
    AnimationTag, BlendMode, CoreError, Document, Frame, FrameId, Rgba8, Rgba32Buffer,
    TagDirection, blend_pixel, div255,
};

/// Hard ceiling on onion-skin ghost frames on either side (previous or next).
pub const MAX_ONION_SKIN_FRAMES: u8 = 16;

/// Playback transport state of a [`TimelinePlayer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackState {
    Stopped,
    Playing,
    Paused,
}

/// Deterministic snapshot returned by each [`TimelinePlayer`] advance, step, seek, or sync call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaybackTick {
    pub frame_index: usize,
    pub frame_id: Option<FrameId>,
    pub sequence_pos: usize,
    pub frame_changed: bool,
    pub loops_completed: u64,
    pub state: PlaybackState,
}

/// Pure-integer millisecond animation timeline playback stepper.
///
/// Shared between headless preview/export pipelines (`PIX-10`) and live UI playback (`PIX-14`).
/// Compiles bit-identically on native targets and `wasm32-unknown-unknown`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelinePlayer {
    state: PlaybackState,
    active_tag: Option<String>,
    direction: TagDirection,
    looping: bool,
    sequence_pos: usize,
    frame_index: usize,
    accumulated_ms: u64,
    completed_loops: u64,
}

impl Default for TimelinePlayer {
    fn default() -> Self {
        Self::new()
    }
}

impl TimelinePlayer {
    /// Create a stopped player positioned at frame `0`, looping `TagDirection::Forward`.
    pub const fn new() -> Self {
        Self {
            state: PlaybackState::Stopped,
            active_tag: None,
            direction: TagDirection::Forward,
            looping: true,
            sequence_pos: 0,
            frame_index: 0,
            accumulated_ms: 0,
            completed_loops: 0,
        }
    }

    pub const fn state(&self) -> PlaybackState {
        self.state
    }

    pub fn active_tag(&self) -> Option<&str> {
        self.active_tag.as_deref()
    }

    pub const fn direction(&self) -> TagDirection {
        self.direction
    }

    pub const fn looping(&self) -> bool {
        self.looping
    }

    pub const fn frame_index(&self) -> usize {
        self.frame_index
    }

    pub const fn sequence_pos(&self) -> usize {
        self.sequence_pos
    }

    pub const fn accumulated_ms(&self) -> u64 {
        self.accumulated_ms
    }

    pub const fn completed_loops(&self) -> u64 {
        self.completed_loops
    }

    /// Start or resume playback.
    pub fn play(&mut self) {
        self.state = PlaybackState::Playing;
    }

    /// Pause playback while retaining the current frame and accumulated milliseconds.
    pub fn pause(&mut self) {
        if self.state == PlaybackState::Playing {
            self.state = PlaybackState::Paused;
        }
    }

    /// Stop playback and reset to the first frame of the active tag or timeline.
    pub fn stop(&mut self, doc: &Document) {
        self.state = PlaybackState::Stopped;
        self.accumulated_ms = 0;
        self.sequence_pos = 0;
        self.completed_loops = 0;
        let _ = self.sync(doc);
    }

    /// Enable or disable looping at the end of a cycle.
    pub fn set_looping(&mut self, looping: bool) {
        self.looping = looping;
    }

    /// Set the playback direction used when no [`AnimationTag`] is active.
    pub fn set_direction(&mut self, doc: &Document, direction: TagDirection) {
        self.direction = direction;
        self.sequence_pos = 0;
        self.accumulated_ms = 0;
        let _ = self.sync(doc);
    }

    /// Bind playback to a named [`AnimationTag`], or pass `None` to play the entire timeline.
    pub fn set_tag(&mut self, doc: &Document, tag_name: Option<&str>) -> Result<(), CoreError> {
        match tag_name {
            Some(name) => {
                if doc.tag(name).is_none() {
                    return Err(CoreError::TagNotFound);
                }
                self.active_tag = Some(String::from(name));
            }
            None => {
                self.active_tag = None;
            }
        }
        self.sequence_pos = 0;
        self.accumulated_ms = 0;
        self.completed_loops = 0;
        let _ = self.sync(doc);
        Ok(())
    }

    /// Return the resolved frame-index cycle for the active tag (or full timeline).
    pub fn active_sequence(&self, doc: &Document) -> Vec<usize> {
        self.resolve_sequence(doc.frames().len(), doc.tags()).0
    }

    /// Reconcile player position against live document edits (frame/tag insertion or deletion).
    pub fn sync(&mut self, doc: &Document) -> PlaybackTick {
        self.sync_frames(doc.frames(), doc.tags())
    }

    /// Seek directly to `frame_index`, resetting `accumulated_ms`.
    ///
    /// If `frame_index` falls outside the active tag's range, clears `active_tag` so the seek
    /// succeeds against the full timeline.
    pub fn seek_frame(
        &mut self,
        doc: &Document,
        frame_index: usize,
    ) -> Result<PlaybackTick, CoreError> {
        let len = doc.frames().len();
        if frame_index >= len {
            return Err(CoreError::InvalidIndex {
                index: frame_index,
                len,
            });
        }

        let prev_frame = self.frame_index;
        let (seq, tag_valid) = self.resolve_sequence(len, doc.tags());
        if !tag_valid {
            self.active_tag = None;
        }

        if let Some(pos) = seq.iter().position(|&idx| idx == frame_index) {
            self.sequence_pos = pos;
        } else {
            self.active_tag = None;
            let (full_seq, _) = self.resolve_sequence(len, doc.tags());
            self.sequence_pos = full_seq
                .iter()
                .position(|&idx| idx == frame_index)
                .unwrap_or(0);
        }

        self.frame_index = frame_index;
        self.accumulated_ms = 0;

        Ok(PlaybackTick {
            frame_index: self.frame_index,
            frame_id: doc.frames().get(self.frame_index).map(|f| f.id),
            sequence_pos: self.sequence_pos,
            frame_changed: self.frame_index != prev_frame,
            loops_completed: 0,
            state: self.state,
        })
    }

    /// Deterministically step forward by one frame in the active sequence (works in any state).
    pub fn step_next(&mut self, doc: &Document) -> PlaybackTick {
        self.step_by_frames(doc.frames(), doc.tags(), true)
    }

    /// Deterministically step backward by one frame in the active sequence (works in any state).
    pub fn step_prev(&mut self, doc: &Document) -> PlaybackTick {
        self.step_by_frames(doc.frames(), doc.tags(), false)
    }

    /// Advance playback by `delta_ms` integer milliseconds against `doc`.
    pub fn advance_ms(&mut self, doc: &Document, delta_ms: u64) -> PlaybackTick {
        self.advance_frames_ms(doc.frames(), doc.tags(), delta_ms)
    }

    /// Lower-level slice-based integer-millisecond advance API.
    ///
    /// Never panics on empty slices, zero-duration frames (floored to `1 ms`), overlapping or
    /// out-of-range tags, or `u64::MAX` deltas.
    pub fn advance_frames_ms(
        &mut self,
        frames: &[Frame],
        tags: &[AnimationTag],
        delta_ms: u64,
    ) -> PlaybackTick {
        if frames.is_empty() {
            self.active_tag = None;
            self.sequence_pos = 0;
            self.frame_index = 0;
            self.accumulated_ms = 0;
            return PlaybackTick {
                frame_index: 0,
                frame_id: None,
                sequence_pos: 0,
                frame_changed: false,
                loops_completed: 0,
                state: self.state,
            };
        }

        let prev_frame = self.frame_index;
        let (seq, tag_valid) = self.resolve_sequence(frames.len(), tags);
        if !tag_valid {
            self.active_tag = None;
        }
        if self.sequence_pos >= seq.len() {
            self.sequence_pos = seq.len() - 1;
        }
        self.frame_index = seq[self.sequence_pos];

        if self.state != PlaybackState::Playing {
            return PlaybackTick {
                frame_index: self.frame_index,
                frame_id: frames.get(self.frame_index).map(|f| f.id),
                sequence_pos: self.sequence_pos,
                frame_changed: self.frame_index != prev_frame,
                loops_completed: 0,
                state: self.state,
            };
        }

        let mut remaining: u128 = u128::from(self.accumulated_ms) + u128::from(delta_ms);
        let mut loops_delta: u64 = 0;

        if self.looping {
            let cycle_ms: u128 = seq
                .iter()
                .map(|&idx| effective_duration_ms(frames, idx))
                .sum();
            if cycle_ms > 0 && remaining >= cycle_ms {
                let full_cycles = remaining / cycle_ms;
                remaining %= cycle_ms;
                let full_cycles_u64 = u64::try_from(full_cycles).unwrap_or(u64::MAX);
                loops_delta = loops_delta.saturating_add(full_cycles_u64);
            }
        }

        // Consume leftover time strictly less than one cycle (or until end of non-looping cycle).
        let max_steps = seq.len().saturating_add(1);
        for _ in 0..max_steps {
            let cur_frame = seq[self.sequence_pos];
            let dur = effective_duration_ms(frames, cur_frame);
            if remaining < dur {
                break;
            }
            remaining -= dur;

            if self.sequence_pos + 1 < seq.len() {
                self.sequence_pos += 1;
            } else if self.looping {
                self.sequence_pos = 0;
                loops_delta = loops_delta.saturating_add(1);
            } else {
                // Non-looping playback completed one cycle; stop cleanly on the final frame.
                loops_delta = loops_delta.saturating_add(1);
                self.state = PlaybackState::Stopped;
                remaining = 0;
                break;
            }
        }

        self.frame_index = seq[self.sequence_pos];
        self.accumulated_ms = u64::try_from(remaining).unwrap_or(u64::MAX);
        self.completed_loops = self.completed_loops.saturating_add(loops_delta);

        PlaybackTick {
            frame_index: self.frame_index,
            frame_id: frames.get(self.frame_index).map(|f| f.id),
            sequence_pos: self.sequence_pos,
            frame_changed: self.frame_index != prev_frame,
            loops_completed: loops_delta,
            state: self.state,
        }
    }

    /// Render the current playback frame, optionally composited with onion-skinning.
    ///
    /// Shared deterministic render entry point for headless previews and live UI playback.
    pub fn render_current_frame(
        &self,
        doc: &Document,
        onion: Option<&OnionSkinConfig>,
    ) -> Result<Rgba32Buffer, CoreError> {
        let len = doc.frames().len();
        if len == 0 {
            return Err(CoreError::InvalidIndex { index: 0, len: 0 });
        }
        let idx = self.frame_index.min(len - 1);
        match onion {
            Some(cfg) => composite_onion_skin_in_tag(doc, idx, self.active_tag.as_deref(), cfg),
            None => doc.composite_frame(idx),
        }
    }

    fn sync_frames(&mut self, frames: &[Frame], tags: &[AnimationTag]) -> PlaybackTick {
        if frames.is_empty() {
            self.active_tag = None;
            self.sequence_pos = 0;
            self.frame_index = 0;
            self.accumulated_ms = 0;
            return PlaybackTick {
                frame_index: 0,
                frame_id: None,
                sequence_pos: 0,
                frame_changed: false,
                loops_completed: 0,
                state: self.state,
            };
        }

        let prev_frame = self.frame_index;
        let (seq, tag_valid) = self.resolve_sequence(frames.len(), tags);
        if !tag_valid {
            self.active_tag = None;
        }
        if self.sequence_pos >= seq.len() {
            self.sequence_pos = seq.len() - 1;
        }
        self.frame_index = seq[self.sequence_pos];

        PlaybackTick {
            frame_index: self.frame_index,
            frame_id: frames.get(self.frame_index).map(|f| f.id),
            sequence_pos: self.sequence_pos,
            frame_changed: self.frame_index != prev_frame,
            loops_completed: 0,
            state: self.state,
        }
    }

    fn step_by_frames(
        &mut self,
        frames: &[Frame],
        tags: &[AnimationTag],
        forward: bool,
    ) -> PlaybackTick {
        if frames.is_empty() {
            return self.sync_frames(frames, tags);
        }
        let prev_frame = self.frame_index;
        let (seq, tag_valid) = self.resolve_sequence(frames.len(), tags);
        if !tag_valid {
            self.active_tag = None;
        }
        if self.sequence_pos >= seq.len() {
            self.sequence_pos = seq.len() - 1;
        }

        let mut loops_delta = 0u64;
        if forward {
            if self.sequence_pos + 1 < seq.len() {
                self.sequence_pos += 1;
            } else if self.looping {
                self.sequence_pos = 0;
                loops_delta = 1;
            }
        } else if self.sequence_pos > 0 {
            self.sequence_pos -= 1;
        } else if self.looping {
            self.sequence_pos = seq.len() - 1;
            loops_delta = 1;
        }

        self.frame_index = seq[self.sequence_pos];
        self.accumulated_ms = 0;
        self.completed_loops = self.completed_loops.saturating_add(loops_delta);

        PlaybackTick {
            frame_index: self.frame_index,
            frame_id: frames.get(self.frame_index).map(|f| f.id),
            sequence_pos: self.sequence_pos,
            frame_changed: self.frame_index != prev_frame,
            loops_completed: loops_delta,
            state: self.state,
        }
    }

    /// Resolve `(sequence, active_tag_is_valid)` safely for any `frame_count >= 1`.
    fn resolve_sequence(&self, frame_count: usize, tags: &[AnimationTag]) -> (Vec<usize>, bool) {
        if frame_count == 0 {
            return (Vec::new(), false);
        }
        let last = frame_count - 1;

        if let Some(name) = &self.active_tag
            && let Some(tag) = tags.iter().find(|t| &t.name == name)
        {
            let from = tag.from_frame.min(last);
            let to = tag.to_frame.min(last);
            if from <= to {
                return (build_sequence(from, to, tag.direction), true);
            }
        }

        (
            build_sequence(0, last, self.direction),
            self.active_tag.is_none(),
        )
    }
}

fn build_sequence(from_frame: usize, to_frame: usize, direction: TagDirection) -> Vec<usize> {
    match direction {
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

#[inline]
fn effective_duration_ms(frames: &[Frame], idx: usize) -> u128 {
    let raw = frames.get(idx).map_or(1, |f| f.duration_ms);
    u128::from(raw.max(1))
}

// =============================================================================
// Onion-Skinning Compositor
// =============================================================================

/// Layering order for onion-skinning ghost frames relative to the active frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnionSkinPlacement {
    /// Composite ghost frames behind the active frame (default).
    #[default]
    Behind,
    /// Composite ghost frames in front of the active frame.
    InFront,
}

/// Pure-integer configuration for multi-frame onion-skinning compositing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnionSkinConfig {
    /// Number of previous frames to show (`0..=MAX_ONION_SKIN_FRAMES`).
    pub prev_frames: u8,
    /// Number of next frames to show (`0..=MAX_ONION_SKIN_FRAMES`).
    pub next_frames: u8,
    /// Tint color for previous ghost frames (RGB channels).
    pub prev_tint: Rgba8,
    /// Tint color for next ghost frames (RGB channels).
    pub next_tint: Rgba8,
    /// Integer tint strength (`0` = original colors, `255` = solid tint RGB).
    pub tint_strength: u8,
    /// Base integer opacity (`0..=255`) for the nearest ghost (`distance == 1`).
    pub base_opacity: u8,
    /// Linear integer opacity drop per additional frame of distance.
    pub opacity_step: u8,
    /// Wrap ghost frame lookups around the active range boundaries.
    pub loop_range: bool,
    /// Whether ghost frames render behind or in front of the active frame.
    pub placement: OnionSkinPlacement,
}

impl Default for OnionSkinConfig {
    fn default() -> Self {
        Self {
            prev_frames: 2,
            next_frames: 1,
            prev_tint: Rgba8::new(64, 140, 255, 255),
            next_tint: Rgba8::new(64, 220, 128, 255),
            tint_strength: 192,
            base_opacity: 128,
            opacity_step: 32,
            loop_range: false,
            placement: OnionSkinPlacement::Behind,
        }
    }
}

impl OnionSkinConfig {
    /// Validate that ghost frame counts stay within [`MAX_ONION_SKIN_FRAMES`].
    pub const fn validate(&self) -> Result<(), CoreError> {
        if self.prev_frames > MAX_ONION_SKIN_FRAMES {
            return Err(CoreError::LimitExceeded {
                kind: "onion_skin_frames",
                limit: MAX_ONION_SKIN_FRAMES as usize,
                requested: self.prev_frames as usize,
            });
        }
        if self.next_frames > MAX_ONION_SKIN_FRAMES {
            return Err(CoreError::LimitExceeded {
                kind: "onion_skin_frames",
                limit: MAX_ONION_SKIN_FRAMES as usize,
                requested: self.next_frames as usize,
            });
        }
        Ok(())
    }

    /// Compute the integer opacity (`0..=255`) for a ghost frame at `distance >= 1`.
    pub const fn ghost_opacity(&self, distance: u8) -> u8 {
        if distance == 0 {
            return 0;
        }
        let drop = self.opacity_step.saturating_mul(distance - 1);
        self.base_opacity.saturating_sub(drop)
    }
}

/// Composite `frame_index` with multi-frame onion-skinning over the full document timeline.
///
/// Takes `&Document`, guaranteeing zero mutation of source cels or document state.
pub fn composite_onion_skin(
    doc: &Document,
    frame_index: usize,
    config: &OnionSkinConfig,
) -> Result<Rgba32Buffer, CoreError> {
    composite_onion_skin_in_tag(doc, frame_index, None, config)
}

/// Composite `frame_index` with multi-frame onion-skinning, optionally scoped to `tag_name`.
///
/// When `tag_name` is `Some(name)` and resolves to a tag containing `frame_index`, ghost frame
/// lookup and `loop_range` wrapping stay within `tag.from_frame..=tag.to_frame`.
pub fn composite_onion_skin_in_tag(
    doc: &Document,
    frame_index: usize,
    tag_name: Option<&str>,
    config: &OnionSkinConfig,
) -> Result<Rgba32Buffer, CoreError> {
    config.validate()?;
    let frame_count = doc.frames().len();
    if frame_index >= frame_count {
        return Err(CoreError::InvalidIndex {
            index: frame_index,
            len: frame_count,
        });
    }

    if (config.prev_frames == 0 && config.next_frames == 0) || config.base_opacity == 0 {
        return doc.composite_frame(frame_index);
    }

    let (range_start, range_end) = match tag_name.and_then(|name| doc.tag(name)) {
        Some(tag)
            if tag.from_frame <= frame_index
                && frame_index <= tag.to_frame
                && tag.to_frame < frame_count =>
        {
            (tag.from_frame, tag.to_frame)
        }
        _ => (0, frame_count - 1),
    };

    let mut out =
        Rgba32Buffer::new_filled(doc.size().width(), doc.size().height(), Rgba8::TRANSPARENT)?;

    if config.placement == OnionSkinPlacement::InFront {
        let current = doc.composite_frame(frame_index)?;
        composite_opaque_layer(&current, &mut out)?;
    }

    // Previous ghosts: farthest -> nearest so closer ghosts draw on top of farther ones.
    for dist in (1..=config.prev_frames).rev() {
        let opacity = config.ghost_opacity(dist);
        if opacity == 0 {
            continue;
        }
        if let Some(ghost_idx) = resolve_ghost_index(
            frame_index,
            range_start,
            range_end,
            -(dist as isize),
            config.loop_range,
        ) && ghost_idx != frame_index
        {
            let ghost = doc.composite_frame(ghost_idx)?;
            composite_tinted_ghost(
                &ghost,
                config.prev_tint,
                config.tint_strength,
                opacity,
                &mut out,
            )?;
        }
    }

    // Next ghosts: farthest -> nearest.
    for dist in (1..=config.next_frames).rev() {
        let opacity = config.ghost_opacity(dist);
        if opacity == 0 {
            continue;
        }
        if let Some(ghost_idx) = resolve_ghost_index(
            frame_index,
            range_start,
            range_end,
            dist as isize,
            config.loop_range,
        ) && ghost_idx != frame_index
        {
            let ghost = doc.composite_frame(ghost_idx)?;
            composite_tinted_ghost(
                &ghost,
                config.next_tint,
                config.tint_strength,
                opacity,
                &mut out,
            )?;
        }
    }

    if config.placement == OnionSkinPlacement::Behind {
        let current = doc.composite_frame(frame_index)?;
        composite_opaque_layer(&current, &mut out)?;
    }

    Ok(out)
}

fn resolve_ghost_index(
    frame_index: usize,
    range_start: usize,
    range_end: usize,
    offset: isize,
    loop_range: bool,
) -> Option<usize> {
    let span = range_end.checked_sub(range_start)?.checked_add(1)?;
    if span == 0 {
        return None;
    }
    let rel = (frame_index.checked_sub(range_start)?) as isize;
    let target = rel.checked_add(offset)?;
    if loop_range {
        let wrapped = target.rem_euclid(span as isize) as usize;
        Some(range_start + wrapped)
    } else if target >= 0 && (target as usize) < span {
        Some(range_start + (target as usize))
    } else {
        None
    }
}

#[inline]
const fn apply_tint(pixel: Rgba8, tint: Rgba8, strength: u8) -> Rgba8 {
    if pixel.a == 0 || strength == 0 {
        return pixel;
    }
    if strength == 255 {
        return Rgba8::new(tint.r, tint.g, tint.b, pixel.a);
    }
    let s = strength as u32;
    let inv = 255 - s;
    let r = div255((pixel.r as u32) * inv + (tint.r as u32) * s);
    let g = div255((pixel.g as u32) * inv + (tint.g as u32) * s);
    let b = div255((pixel.b as u32) * inv + (tint.b as u32) * s);
    Rgba8::new(r, g, b, pixel.a)
}

fn composite_tinted_ghost(
    src_buf: &Rgba32Buffer,
    tint: Rgba8,
    tint_strength: u8,
    opacity: u8,
    target: &mut Rgba32Buffer,
) -> Result<(), CoreError> {
    for y in 0..src_buf.height() {
        for x in 0..src_buf.width() {
            let src = src_buf.get(x, y)?;
            if src.is_transparent() {
                continue;
            }
            let tinted = apply_tint(src, tint, tint_strength);
            let dst = target.get(x, y)?;
            let blended = blend_pixel(BlendMode::Normal, dst, tinted, opacity);
            target.set(x, y, blended)?;
        }
    }
    Ok(())
}

fn composite_opaque_layer(
    src_buf: &Rgba32Buffer,
    target: &mut Rgba32Buffer,
) -> Result<(), CoreError> {
    for y in 0..src_buf.height() {
        for x in 0..src_buf.width() {
            let src = src_buf.get(x, y)?;
            if src.is_transparent() {
                continue;
            }
            let dst = target.get(x, y)?;
            let blended = blend_pixel(BlendMode::Normal, dst, src, 255);
            target.set(x, y, blended)?;
        }
    }
    Ok(())
}
