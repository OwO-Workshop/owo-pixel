//! Fail-closed `~/.config/owo/pixel.toml` configuration aligned with
//! `.owo-spec/schemas/v1/pixel.schema.json`.

use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use owo_pixel_core::{
    DEFAULT_MAX_CANVAS_DIM, DEFAULT_MAX_FRAMES, DEFAULT_MAX_LAYERS, DEFAULT_MAX_UNDO_BATCHES,
    DocumentLimits, HistoryLimits, MAX_CANVAS_DIM, MAX_FRAMES, MAX_LAYERS, MAX_UNDO_BATCHES,
    MIN_CANVAS_DIM, MIN_UNDO_BATCHES,
};
use serde::{Deserialize, Serialize};

use crate::error::DaemonError;
use crate::paths::validate_safe_path_str;

/// Hard maximum idle timeout for Instant Human Takeover Lock (`schemas/v1/pixel.schema.json`).
pub const MAX_IDLE_RELEASE_SECS: u64 = 3600;
/// Default idle timeout for Instant Human Takeover Lock (`30 s`).
pub const DEFAULT_IDLE_RELEASE_SECS: u64 = 30;
/// Maximum number of configured workspace export roots.
pub const MAX_ALLOWED_ROOTS: usize = 16;
/// Maximum `pixel.toml` file size read from disk (`64 KiB`).
pub const MAX_CONFIG_FILE_BYTES: usize = 65_536;

fn default_true() -> bool {
    true
}

fn default_max_width() -> u16 {
    DEFAULT_MAX_CANVAS_DIM
}

fn default_max_height() -> u16 {
    DEFAULT_MAX_CANVAS_DIM
}

fn default_max_frames() -> usize {
    DEFAULT_MAX_FRAMES
}

fn default_max_layers() -> usize {
    DEFAULT_MAX_LAYERS
}

fn default_max_undo_steps() -> usize {
    DEFAULT_MAX_UNDO_BATCHES
}

fn default_idle_release_secs() -> u64 {
    DEFAULT_IDLE_RELEASE_SECS
}

/// Top-level `~/.config/owo/pixel.toml` configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PixelConfig {
    pub schema_version: u32,
    #[serde(default = "default_true")]
    pub local_only: bool,
    #[serde(default)]
    pub control_socket_path: Option<String>,
    #[serde(default)]
    pub canvas: CanvasLimitsConfig,
    #[serde(default)]
    pub history: HistoryConfig,
    #[serde(default)]
    pub export: ExportConfig,
    #[serde(default)]
    pub takeover_lock: TakeoverLockConfig,
}

/// Canvas dimension, frame, and layer caps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanvasLimitsConfig {
    #[serde(default = "default_max_width")]
    pub max_width: u16,
    #[serde(default = "default_max_height")]
    pub max_height: u16,
    #[serde(default = "default_max_frames")]
    pub max_frames: usize,
    #[serde(default = "default_max_layers")]
    pub max_layers: usize,
}

impl Default for CanvasLimitsConfig {
    fn default() -> Self {
        Self {
            max_width: DEFAULT_MAX_CANVAS_DIM,
            max_height: DEFAULT_MAX_CANVAS_DIM,
            max_frames: DEFAULT_MAX_FRAMES,
            max_layers: DEFAULT_MAX_LAYERS,
        }
    }
}

/// Bounded undo/redo stack policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryConfig {
    #[serde(default = "default_max_undo_steps")]
    pub max_undo_steps: usize,
    #[serde(default = "default_true")]
    pub collapse_agent_batches: bool,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            max_undo_steps: DEFAULT_MAX_UNDO_BATCHES,
            collapse_agent_batches: true,
        }
    }
}

/// Workspace export confinement policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportConfig {
    #[serde(default)]
    pub allowed_roots: Option<Vec<String>>,
    #[serde(default = "default_true")]
    pub reject_symlinks: bool,
    #[serde(default = "default_true")]
    pub atomic_writes: bool,
}

impl Default for ExportConfig {
    fn default() -> Self {
        Self {
            allowed_roots: None,
            reject_symlinks: true,
            atomic_writes: true,
        }
    }
}

/// Instant Human Takeover Lock policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TakeoverLockConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub allow_agent_release: bool,
    #[serde(default = "default_idle_release_secs")]
    pub idle_release_secs: u64,
    #[serde(default = "default_true")]
    pub engage_on_pointer_down: bool,
}

impl Default for TakeoverLockConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            allow_agent_release: false,
            idle_release_secs: DEFAULT_IDLE_RELEASE_SECS,
            engage_on_pointer_down: true,
        }
    }
}

impl Default for PixelConfig {
    fn default() -> Self {
        Self {
            schema_version: 1,
            local_only: true,
            control_socket_path: None,
            canvas: CanvasLimitsConfig::default(),
            history: HistoryConfig::default(),
            export: ExportConfig::default(),
            takeover_lock: TakeoverLockConfig::default(),
        }
    }
}

impl PixelConfig {
    /// Parse TOML text and validate all fail-closed schema invariants.
    pub fn parse_toml(raw: &str) -> Result<Self, DaemonError> {
        if raw.len() > MAX_CONFIG_FILE_BYTES {
            return Err(DaemonError::LimitExceeded {
                kind: "config_file_bytes",
                limit: MAX_CONFIG_FILE_BYTES,
                requested: raw.len(),
            });
        }
        let cfg: Self = toml::from_str(raw)
            .map_err(|err| DaemonError::ConfigInvalid(format!("toml parse error: {err}")))?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// Load and strictly validate `pixel.toml` from `path` (rejecting symlinks and oversized files).
    pub fn load_from_file(path: &Path) -> Result<Self, DaemonError> {
        let meta = fs::symlink_metadata(path)?;
        if meta.file_type().is_symlink() {
            return Err(DaemonError::PathRejected {
                reason: "config_file_is_symlink",
            });
        }
        if !meta.is_file() {
            return Err(DaemonError::ConfigInvalid(
                "config path is not a regular file".into(),
            ));
        }
        if meta.len() > MAX_CONFIG_FILE_BYTES as u64 {
            return Err(DaemonError::LimitExceeded {
                kind: "config_file_bytes",
                limit: MAX_CONFIG_FILE_BYTES,
                requested: usize::try_from(meta.len()).unwrap_or(usize::MAX),
            });
        }
        let raw = fs::read_to_string(path)?;
        Self::parse_toml(&raw)
    }

    /// Load `pixel.toml` if present, or return validated defaults if missing.
    pub fn load_or_default(path: &Path) -> Result<Self, DaemonError> {
        match fs::symlink_metadata(path) {
            Ok(_) => Self::load_from_file(path),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(DaemonError::Io(err)),
        }
    }

    /// Enforce every `const` and range invariant from `.owo-spec/schemas/v1/pixel.schema.json`.
    pub fn validate(&self) -> Result<(), DaemonError> {
        if self.schema_version != 1 {
            return Err(DaemonError::ConfigInvalid(format!(
                "schema_version must be 1, got {}",
                self.schema_version
            )));
        }
        if !self.local_only {
            return Err(DaemonError::ConfigInvalid(
                "local_only must be true (Zone B1 zero-network invariant)".into(),
            ));
        }
        if let Some(ref sock) = self.control_socket_path {
            validate_safe_path_str(sock)?;
        }
        if self.canvas.max_width < MIN_CANVAS_DIM || self.canvas.max_width > MAX_CANVAS_DIM {
            return Err(DaemonError::ConfigInvalid(format!(
                "canvas.max_width {} out of bounds [{MIN_CANVAS_DIM}..={MAX_CANVAS_DIM}]",
                self.canvas.max_width
            )));
        }
        if self.canvas.max_height < MIN_CANVAS_DIM || self.canvas.max_height > MAX_CANVAS_DIM {
            return Err(DaemonError::ConfigInvalid(format!(
                "canvas.max_height {} out of bounds [{MIN_CANVAS_DIM}..={MAX_CANVAS_DIM}]",
                self.canvas.max_height
            )));
        }
        if self.canvas.max_frames == 0 || self.canvas.max_frames > MAX_FRAMES {
            return Err(DaemonError::ConfigInvalid(format!(
                "canvas.max_frames {} out of bounds [1..={MAX_FRAMES}]",
                self.canvas.max_frames
            )));
        }
        if self.canvas.max_layers == 0 || self.canvas.max_layers > MAX_LAYERS {
            return Err(DaemonError::ConfigInvalid(format!(
                "canvas.max_layers {} out of bounds [1..={MAX_LAYERS}]",
                self.canvas.max_layers
            )));
        }
        if self.history.max_undo_steps < MIN_UNDO_BATCHES
            || self.history.max_undo_steps > MAX_UNDO_BATCHES
        {
            return Err(DaemonError::ConfigInvalid(format!(
                "history.max_undo_steps {} out of bounds [{MIN_UNDO_BATCHES}..={MAX_UNDO_BATCHES}]",
                self.history.max_undo_steps
            )));
        }
        if !self.export.reject_symlinks {
            return Err(DaemonError::ConfigInvalid(
                "export.reject_symlinks must be true".into(),
            ));
        }
        if !self.export.atomic_writes {
            return Err(DaemonError::ConfigInvalid(
                "export.atomic_writes must be true".into(),
            ));
        }
        if let Some(ref roots) = self.export.allowed_roots {
            if roots.is_empty() {
                return Err(DaemonError::ConfigInvalid(
                    "export.allowed_roots must have at least 1 entry when specified".into(),
                ));
            }
            if roots.len() > MAX_ALLOWED_ROOTS {
                return Err(DaemonError::ConfigInvalid(format!(
                    "export.allowed_roots count {} exceeds max {MAX_ALLOWED_ROOTS}",
                    roots.len()
                )));
            }
            let mut seen = BTreeSet::new();
            for root in roots {
                validate_safe_path_str(root)?;
                if !seen.insert(root.as_str()) {
                    return Err(DaemonError::ConfigInvalid(format!(
                        "duplicate export.allowed_roots entry: {root}"
                    )));
                }
            }
        }
        if !self.takeover_lock.enabled {
            return Err(DaemonError::ConfigInvalid(
                "takeover_lock.enabled must be true".into(),
            ));
        }
        if self.takeover_lock.allow_agent_release {
            return Err(DaemonError::ConfigInvalid(
                "takeover_lock.allow_agent_release must be false".into(),
            ));
        }
        if self.takeover_lock.idle_release_secs > MAX_IDLE_RELEASE_SECS {
            return Err(DaemonError::ConfigInvalid(format!(
                "takeover_lock.idle_release_secs {} exceeds max {MAX_IDLE_RELEASE_SECS}",
                self.takeover_lock.idle_release_secs
            )));
        }
        Ok(())
    }

    /// Convert validated canvas config into core [`DocumentLimits`].
    pub fn document_limits(&self) -> Result<DocumentLimits, DaemonError> {
        Ok(DocumentLimits::new(
            self.canvas.max_width,
            self.canvas.max_height,
            self.canvas.max_frames,
            self.canvas.max_layers,
        )?)
    }

    /// Convert validated history config into core [`HistoryLimits`].
    pub fn history_limits(&self) -> Result<HistoryLimits, DaemonError> {
        Ok(HistoryLimits::new(
            self.history.max_undo_steps,
            self.history.collapse_agent_batches,
        )?)
    }
}
