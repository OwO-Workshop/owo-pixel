//! Authoritative document session manager, `PixelEvent` / `DirtyRect` event builder,
//! confined workspace exporter, and deterministic transcript replay engine.

mod dispatch;
mod export;
mod parse;
mod tools;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use owo_pixel_core::{
    ActorId, CommandBus, DirtyRect, LayerKind, PixelEvent, PixelEventKind, SelectionMask,
    TagDirection,
};
use owo_pixel_io::{
    AsepriteDecodeLimits, OpixDecodeLimits, OpixMetadata, encode_document, encode_opix,
    load_aseprite, load_opix, write_atomic,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::abilities::{TOPIC_DIRTY_RECT, TOPIC_DOC_CHANGED};
use crate::approvals::ApprovalStore;
use crate::config::PixelConfig;
use crate::error::DaemonError;
use crate::paths::{reject_traversal_or_control, resolve_workspace_path};
use crate::policy::ApprovalRequirements;
use crate::takeover::HumanTakeoverLock;

use self::parse::{
    format_actor, format_blend_mode, format_color_mode, parse_actor, req_str, validate_doc_id,
};

/// Maximum width or height permitted in a single `pixel.read_region` RPC call (`64x64`).
pub const MAX_READ_REGION_DIM: u16 = 64;
/// Maximum existing target file bytes read when computing a `before_blake3` diff preview (`16 MiB`).
const MAX_BEFORE_HASH_BYTES: u64 = 16 * 1024 * 1024;

/// Hard upper bound on simultaneously open documents in a single daemon instance.
pub const MAX_OPEN_DOCUMENTS: usize = 64;
/// Bounded per-document resize undo/redo snapshot cap.
pub const MAX_RESIZE_SNAPSHOTS: usize = 16;
/// Maximum edits permitted inside a single `pixel.paint_batch` RPC call.
pub const MAX_BATCH_EDITS: usize = 4_096;
/// Maximum vertices permitted in a single `pixel.selection_op` lasso polygon.
pub const MAX_LASSO_VERTICES: usize = 4_096;
/// Maximum event payload bytes (`SPEC.md` §6.7: `4 KiB`).
pub const MAX_EVENT_PAYLOAD_BYTES: usize = 4_096;
/// Maximum UTF-8 byte length for user-supplied batch labels and takeover reasons.
pub const MAX_LABEL_OR_REASON_BYTES: usize = 128;
/// Maximum inline base64 PNG bytes returned by `pixel.frame_render` (leaves headroom under the `256 KiB` RPC cap).
pub const MAX_INLINE_PREVIEW_B64_BYTES: usize = 180 * 1024;

/// JSON-serializable dirty rectangle for `owo ui pixel` Canvas2D live mirroring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirtyRectJson {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

impl From<DirtyRect> for DirtyRectJson {
    fn from(r: DirtyRect) -> Self {
        Self {
            x: r.x,
            y: r.y,
            w: r.w,
            h: r.h,
        }
    }
}

/// Compact (`<= 4 KiB`) live-watchable event fanned out to subscribed `owo ui pixel` clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PixelEventNotification {
    pub topic: String,
    pub seq: u64,
    pub doc_id: Option<String>,
    pub revision: u64,
    pub actor: String,
    pub batch_id: Option<u64>,
    pub dirty_rect: Option<DirtyRectJson>,
    pub layer_id: Option<u32>,
    pub frame_id: Option<u32>,
    pub kind: String,
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub takeover_active: Option<bool>,
}

impl PixelEventNotification {
    /// Convert into a JSON object map verified to fit within the `4 KiB` event cap.
    pub fn to_payload_map(&self) -> Result<Map<String, Value>, DaemonError> {
        let val = serde_json::to_value(self)
            .map_err(|err| DaemonError::InvalidParams(format!("serialize event: {err}")))?;
        let bytes = serde_json::to_vec(&val)
            .map_err(|err| DaemonError::InvalidParams(format!("encode event: {err}")))?;
        if bytes.len() > MAX_EVENT_PAYLOAD_BYTES {
            return Err(DaemonError::FrameTooLarge {
                limit: MAX_EVENT_PAYLOAD_BYTES,
                actual: bytes.len(),
            });
        }
        match val {
            Value::Object(map) => Ok(map),
            _ => Err(DaemonError::InvalidParams(
                "event notification did not serialize to object".into(),
            )),
        }
    }
}

/// Single step in a deterministic `owo-ctl/v1` session transcript (Tier 3 Sim).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptStep {
    pub now_ms: u64,
    pub command: String,
    pub arguments: Map<String, Value>,
    #[serde(default)]
    pub expect_error_code: Option<String>,
}

/// Result of replaying a deterministic `owo-ctl/v1` session transcript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplaySummary {
    pub steps_executed: usize,
    pub expected_rejections: usize,
    pub events_emitted: usize,
    pub state_blake3: String,
}

#[derive(Debug)]
struct ResizeSnapshot {
    bus: CommandBus,
    selection: Option<SelectionMask>,
}

/// Authoritative in-memory document + takeover-lock engine inside `libexec/owo-pixeld`.
#[derive(Debug)]
pub struct PixelEngine {
    config: PixelConfig,
    config_path: Option<PathBuf>,
    allowed_roots: Vec<PathBuf>,
    docs: BTreeMap<String, CommandBus>,
    selections: BTreeMap<String, SelectionMask>,
    resize_undo: BTreeMap<String, Vec<ResizeSnapshot>>,
    resize_redo: BTreeMap<String, Vec<ResizeSnapshot>>,
    takeover: HumanTakeoverLock,
    approvals: ApprovalStore,
    approval_requirements: ApprovalRequirements,
    next_doc_seq: u64,
    event_seq: u64,
}

impl PixelEngine {
    /// Construct a new engine from validated [`PixelConfig`] and resolved workspace roots.
    pub fn new(config: PixelConfig, allowed_roots: Vec<PathBuf>) -> Result<Self, DaemonError> {
        config.validate()?;
        let takeover = HumanTakeoverLock::new(config.takeover_lock.idle_release_secs);
        Ok(Self {
            config,
            config_path: None,
            allowed_roots,
            docs: BTreeMap::new(),
            selections: BTreeMap::new(),
            resize_undo: BTreeMap::new(),
            resize_redo: BTreeMap::new(),
            takeover,
            approvals: ApprovalStore::in_memory(),
            approval_requirements: ApprovalRequirements::default(),
            next_doc_seq: 1,
            event_seq: 1,
        })
    }

    /// Construct a new engine with disk-backed Pillar 5 approval storage and config file target.
    pub fn with_state_and_config_path(
        config: PixelConfig,
        allowed_roots: Vec<PathBuf>,
        state_dir: &Path,
        config_path: Option<PathBuf>,
    ) -> Result<Self, DaemonError> {
        config.validate()?;
        let takeover = HumanTakeoverLock::new(config.takeover_lock.idle_release_secs);
        let approvals = ApprovalStore::with_state_dir(state_dir)?;
        Ok(Self {
            config,
            config_path,
            allowed_roots,
            docs: BTreeMap::new(),
            selections: BTreeMap::new(),
            resize_undo: BTreeMap::new(),
            resize_redo: BTreeMap::new(),
            takeover,
            approvals,
            approval_requirements: ApprovalRequirements::default(),
            next_doc_seq: 1,
            event_seq: 1,
        })
    }

    /// Configure opt-in Pillar 5 Micro-Approval Card requirements derived from `mcp-policy.toml`.
    pub fn set_approval_requirements(&mut self, requirements: ApprovalRequirements) {
        self.approval_requirements = requirements;
    }

    /// Active opt-in Pillar 5 Micro-Approval Card requirements.
    #[must_use]
    pub fn approval_requirements(&self) -> ApprovalRequirements {
        self.approval_requirements
    }

    #[must_use]
    pub fn document_count(&self) -> usize {
        self.docs.len()
    }

    #[must_use]
    pub fn takeover_snapshot(&self) -> crate::takeover::TakeoverStatus {
        self.takeover.snapshot()
    }

    /// Dispatch a namespaced `pixel.<action>` command with deterministic `now_ms`.
    pub fn replay_transcript(
        &mut self,
        steps: &[TranscriptStep],
    ) -> Result<ReplaySummary, DaemonError> {
        let mut expected_rejections = 0usize;
        let mut events_emitted = 0usize;

        for (idx, step) in steps.iter().enumerate() {
            match self.dispatch_command(&step.command, &step.arguments, step.now_ms) {
                Ok((_, events)) => {
                    if let Some(ref want_err) = step.expect_error_code {
                        return Err(DaemonError::InvalidParams(format!(
                            "transcript step {idx} ({}) expected error {want_err}, but succeeded",
                            step.command
                        )));
                    }
                    events_emitted += events.len();
                }
                Err(err) => match step.expect_error_code.as_deref() {
                    Some(want) if err.code() == want => {
                        expected_rejections += 1;
                    }
                    Some(want) => {
                        return Err(DaemonError::InvalidParams(format!(
                            "transcript step {idx} ({}) expected error {want}, got {} ({err})",
                            step.command,
                            err.code()
                        )));
                    }
                    None => return Err(err),
                },
            }
        }

        Ok(ReplaySummary {
            steps_executed: steps.len(),
            expected_rejections,
            events_emitted,
            state_blake3: self.state_digest()?,
        })
    }

    /// Compute a deterministic BLAKE3 hex digest over all open documents, revisions, and lock state.
    pub fn state_digest(&self) -> Result<String, DaemonError> {
        let mut hasher = blake3::Hasher::new();
        let lock = self.takeover.snapshot();
        hasher.update(if lock.active {
            b"LOCK:1\n"
        } else {
            b"LOCK:0\n"
        });
        for (doc_id, bus) in &self.docs {
            hasher.update(b"DOC:");
            hasher.update(doc_id.as_bytes());
            hasher.update(b":REV:");
            hasher.update(&bus.revision().to_le_bytes());
            hasher.update(&bus.undo_len().to_le_bytes());
            hasher.update(&bus.redo_len().to_le_bytes());
            let encoded = encode_document(bus.doc())?;
            hasher.update(&(encoded.len() as u64).to_le_bytes());
            hasher.update(&encoded);
            if let Some(mask) = self.selections.get(doc_id)
                && !mask.is_empty()
            {
                hasher.update(b":SEL:");
                hasher.update(&mask.selected_count().to_le_bytes());
                let w = mask.size().width();
                let h = mask.size().height();
                for y in 0..h {
                    for x in 0..w {
                        hasher.update(&[u8::from(mask.contains(x, y))]);
                    }
                }
            }
        }
        Ok(hasher.finalize().to_hex().to_string())
    }

    pub(super) fn alloc_event_seq(&mut self) -> u64 {
        let seq = self.event_seq;
        self.event_seq = self.event_seq.saturating_add(1);
        seq
    }

    pub(super) fn cmd_doc_save(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        let doc_id = req_str(args, "doc_id")?.to_owned();
        let raw_path = req_str(args, "path")?;
        let candidate = Path::new(raw_path);
        reject_traversal_or_control(candidate)?;

        let resolved_in_workspace = resolve_workspace_path(&self.allowed_roots, candidate);
        let (confined_root, target) = match resolved_in_workspace {
            Ok(pair) => pair,
            Err(DaemonError::PathRejected {
                reason: "outside_confined_root",
            }) => {
                // Agents must use the dedicated `owo_pixel_export_outside_workspace` tool so MCP
                // policy/denylists and opt-in Pillar 5 approval gates can never be bypassed via `save`.
                if matches!(actor, ActorId::Agent(_)) {
                    return Err(DaemonError::PathRejected {
                        reason: "outside_confined_root",
                    });
                }
                // Reject symlink escapes rooted inside workspace; only genuine outside-workspace paths trigger Pillar 5 approval.
                let starts_inside_root = self.allowed_roots.iter().any(|root| {
                    candidate.starts_with(root)
                        || std::fs::canonicalize(root)
                            .map(|c| candidate.starts_with(&c))
                            .unwrap_or(false)
                });
                if starts_inside_root {
                    return Err(DaemonError::PathRejected {
                        reason: "symlink_escape_outside_workspace",
                    });
                }
                let mut approval_args = args.clone();
                approval_args.insert("format".into(), Value::String("opix".into()));
                return self.execute_approved_export(
                    "export_outside_workspace",
                    &approval_args,
                    now_ms,
                    false,
                );
            }
            Err(err) => return Err(err),
        };

        let (bytes, blake3_hex, revision) = {
            let bus = self.get_doc(&doc_id)?;
            let doc = bus.doc();
            let encoded = encode_opix(doc, &OpixMetadata::default())?;
            let digest = blake3::hash(&encoded).to_hex().to_string();
            write_atomic(&target, &encoded, Some(&confined_root))?;
            (encoded.len(), digest, bus.revision())
        };

        let notif = PixelEventNotification {
            topic: TOPIC_DOC_CHANGED.to_owned(),
            seq: self.alloc_event_seq(),
            doc_id: Some(doc_id.clone()),
            revision,
            actor: format_actor(&actor),
            batch_id: None,
            dirty_rect: None,
            layer_id: None,
            frame_id: None,
            kind: "doc_saved".to_owned(),
            label: Some("doc_save".to_owned()),
            takeover_active: None,
        };

        Ok((
            json!({
                "doc_id": doc_id,
                "path": target.to_string_lossy(),
                "bytes": bytes,
                "blake3": blake3_hex,
                "revision": revision,
            }),
            vec![notif],
        ))
    }

    pub(super) fn cmd_doc_open(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        if self.docs.len() >= MAX_OPEN_DOCUMENTS {
            return Err(DaemonError::LimitExceeded {
                kind: "open_documents",
                limit: MAX_OPEN_DOCUMENTS,
                requested: self.docs.len() + 1,
            });
        }
        let raw_path = req_str(args, "path")?;
        let (confined_root, resolved) =
            resolve_workspace_path(&self.allowed_roots, Path::new(raw_path))?;
        let doc_limits = self.config.document_limits()?;
        let explicit_format = match args.get("format") {
            None => None,
            Some(Value::String(s)) => match s.as_str() {
                "opix" | "aseprite" => Some(s.as_str()),
                other => {
                    return Err(DaemonError::InvalidParams(format!(
                        "unsupported doc_open format '{other}' (expected 'opix' or 'aseprite')"
                    )));
                }
            },
            Some(_) => {
                return Err(DaemonError::InvalidParams(
                    "format must be 'opix' or 'aseprite'".into(),
                ));
            }
        };
        let detected_format = explicit_format.unwrap_or_else(|| {
            match resolved
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("aseprite" | "ase") => "aseprite",
                _ => "opix",
            }
        });
        let doc = match detected_format {
            "aseprite" => {
                let ase_limits = AsepriteDecodeLimits {
                    document: doc_limits,
                    ..AsepriteDecodeLimits::default()
                };
                load_aseprite(&resolved, &ase_limits, Some(&confined_root))?.document
            }
            _ => {
                let decode_limits = OpixDecodeLimits {
                    document: doc_limits,
                    ..OpixDecodeLimits::default()
                };
                load_opix(&resolved, &decode_limits, Some(&confined_root))?.document
            }
        };
        let hist_limits = self.config.history_limits()?;

        let doc_id = match args.get("doc_id").and_then(Value::as_str) {
            Some(id) => {
                validate_doc_id(id)?;
                if self.docs.contains_key(id) {
                    return Err(DaemonError::InvalidParams(format!(
                        "document '{id}' already exists"
                    )));
                }
                id.to_owned()
            }
            None => loop {
                let seq = self.next_doc_seq;
                self.next_doc_seq = self.next_doc_seq.saturating_add(1);
                let candidate = format!("doc_{seq}");
                if !self.docs.contains_key(&candidate) {
                    break candidate;
                }
            },
        };
        self.selections.remove(&doc_id);
        self.resize_undo.remove(&doc_id);
        self.resize_redo.remove(&doc_id);

        let width = doc.size().width();
        let height = doc.size().height();
        let color_mode = format_color_mode(doc.color_mode());
        let first_layer = doc.root_layers().first().copied().map(|id| id.0);
        let first_frame = doc.frames().first().map(|f| f.id.0);
        let layers: Vec<Value> = doc
            .root_layers()
            .iter()
            .filter_map(|id| doc.layer(*id))
            .filter(|layer| layer.kind() == LayerKind::Image)
            .map(|layer| {
                json!({
                    "id": layer.id().0,
                    "name": layer.name(),
                    "visible": layer.visible(),
                    "locked": layer.locked(),
                    "opacity": layer.opacity(),
                    "blend_mode": format_blend_mode(layer.blend_mode()),
                })
            })
            .collect();
        let frames: Vec<Value> = doc
            .frames()
            .iter()
            .map(|f| json!({ "id": f.id.0, "duration_ms": f.duration_ms }))
            .collect();
        let tags: Vec<Value> = doc
            .tags()
            .iter()
            .map(|t| {
                json!({
                    "name": t.name,
                    "from": t.from_frame,
                    "to": t.to_frame,
                    "direction": match t.direction {
                        TagDirection::Forward => "forward",
                        TagDirection::Reverse => "reverse",
                        TagDirection::PingPong => "ping_pong",
                    },
                })
            })
            .collect();
        let palette: Vec<[u8; 4]> = doc
            .palette()
            .entries()
            .iter()
            .map(|c| [c.r, c.g, c.b, c.a])
            .collect();

        let bus = CommandBus::new(doc, hist_limits)?;
        self.docs.insert(doc_id.clone(), bus);

        let notif = PixelEventNotification {
            topic: TOPIC_DOC_CHANGED.to_owned(),
            seq: self.alloc_event_seq(),
            doc_id: Some(doc_id.clone()),
            revision: 0,
            actor: format_actor(&actor),
            batch_id: None,
            dirty_rect: Some(DirtyRectJson {
                x: 0,
                y: 0,
                w: width,
                h: height,
            }),
            layer_id: first_layer,
            frame_id: first_frame,
            kind: "doc_opened".to_owned(),
            label: Some("doc_open".to_owned()),
            takeover_active: None,
        };

        Ok((
            json!({
                "doc_id": doc_id,
                "path": resolved.to_string_lossy(),
                "width": width,
                "height": height,
                "color_mode": color_mode,
                "revision": 0,
                "layers": layers,
                "frames": frames,
                "tags": tags,
                "palette": palette,
            }),
            vec![notif],
        ))
    }

    pub(super) fn build_event_notif(
        &mut self,
        doc_id: &str,
        ev: &PixelEvent,
        layer_id: Option<u32>,
        frame_id: Option<u32>,
        label: Option<String>,
    ) -> PixelEventNotification {
        let kind = match &ev.kind {
            PixelEventKind::BatchStarted { .. } => "batch_started",
            PixelEventKind::CommandApplied { .. } => "command_applied",
            PixelEventKind::BatchCommitted { .. } => "batch_committed",
            PixelEventKind::BatchAborted { .. } => "batch_aborted",
            PixelEventKind::Undone { .. } => "undone",
            PixelEventKind::Redone { .. } => "redone",
        };
        PixelEventNotification {
            topic: TOPIC_DIRTY_RECT.to_owned(),
            seq: self.alloc_event_seq(),
            doc_id: Some(doc_id.to_owned()),
            revision: ev.revision,
            actor: format_actor(&ev.actor),
            batch_id: ev.batch_id.map(|b| b.0),
            dirty_rect: ev.dirty_rect.map(DirtyRectJson::from),
            layer_id,
            frame_id,
            kind: kind.to_owned(),
            label,
            takeover_active: None,
        }
    }

    pub(super) fn get_doc(&self, doc_id: &str) -> Result<&CommandBus, DaemonError> {
        self.docs
            .get(doc_id)
            .ok_or_else(|| DaemonError::DocumentNotFound(doc_id.to_owned()))
    }

    pub(super) fn get_doc_mut(&mut self, doc_id: &str) -> Result<&mut CommandBus, DaemonError> {
        // Any mutating command invalidates pending resize redo snapshots for this doc.
        self.resize_redo.remove(doc_id);
        self.docs
            .get_mut(doc_id)
            .ok_or_else(|| DaemonError::DocumentNotFound(doc_id.to_owned()))
    }
}
