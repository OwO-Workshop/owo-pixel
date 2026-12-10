//! Structured JSONL logging integration for `owo-pixeld` backed by `owo_ctl::logging`
//! (`policies/logging.md`, `ADR-0002`).
//!
//! - Service ID: `"pixel"` (`~/Library/Logs/OwO/pixel.jsonl`, `0700` dir / `0600` file, `O_NOFOLLOW`).
//! - Level precedence: `OWO_LOG` > `logging.services.pixel` > `logging.level` > `info`.
//! - Live hot reload via `owod` `config.changed` notifications and standalone `owo.toml` watcher.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use owo_ctl::DirWatcher;
use owo_ctl::logging::{
    DEFAULT_MAX_FILE_MB, DEFAULT_MAX_ROTATED_FILES, LogContext, LogLevel, LoggerConfig,
    MAX_MAX_FILE_MB, MAX_MAX_ROTATED_FILES, MIN_MAX_FILE_MB, MIN_MAX_ROTATED_FILES, OwoLogger,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::abilities::PIXEL_SERVICE_ID;
use crate::config::MAX_CONFIG_FILE_BYTES;
use crate::error::DaemonError;
use crate::paths::expand_tilde;

static SINK_WARNED: AtomicBool = AtomicBool::new(false);

/// Parsed `[logging]` settings from `~/.config/owo/owo.toml` for the `pixel` service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwoLoggingSettings {
    pub level: LogLevel,
    pub pixel_level: Option<LogLevel>,
    pub max_file_mb: u64,
    pub max_rotated_files: usize,
}

impl Default for OwoLoggingSettings {
    fn default() -> Self {
        Self {
            level: LogLevel::Info,
            pixel_level: None,
            max_file_mb: DEFAULT_MAX_FILE_MB,
            max_rotated_files: DEFAULT_MAX_ROTATED_FILES,
        }
    }
}

#[derive(Debug, Deserialize, Default)]
struct OwoTomlPartial {
    #[serde(default)]
    logging: Option<OwoLoggingSection>,
}

#[derive(Debug, Deserialize, Default)]
struct OwoLoggingSection {
    #[serde(default)]
    level: Option<LogLevel>,
    #[serde(default)]
    max_file_mb: Option<u64>,
    #[serde(default)]
    max_rotated_files: Option<usize>,
    #[serde(default)]
    services: BTreeMap<String, LogLevel>,
}

/// Resolve the canonical shared OwO hub config path (`~/.config/owo/owo.toml`).
#[must_use]
pub fn default_owo_config_path() -> Option<PathBuf> {
    expand_tilde("~/.config/owo/owo.toml").ok()
}

/// Parse `[logging]` settings from raw `owo.toml` text (ignoring unrelated hub sections).
pub fn parse_owo_logging_toml(raw: &str) -> Result<OwoLoggingSettings, DaemonError> {
    if raw.len() > MAX_CONFIG_FILE_BYTES {
        return Err(DaemonError::LimitExceeded {
            kind: "owo_config_file_bytes",
            limit: MAX_CONFIG_FILE_BYTES,
            requested: raw.len(),
        });
    }
    let parsed: OwoTomlPartial = toml::from_str(raw)
        .map_err(|err| DaemonError::ConfigInvalid(format!("owo.toml parse error: {err}")))?;
    let Some(section) = parsed.logging else {
        return Ok(OwoLoggingSettings::default());
    };
    let level = section.level.unwrap_or(LogLevel::Info);
    let pixel_level = section.services.get(PIXEL_SERVICE_ID).copied();
    let max_file_mb = section
        .max_file_mb
        .unwrap_or(DEFAULT_MAX_FILE_MB)
        .clamp(MIN_MAX_FILE_MB, MAX_MAX_FILE_MB);
    let max_rotated_files = section
        .max_rotated_files
        .unwrap_or(DEFAULT_MAX_ROTATED_FILES)
        .clamp(MIN_MAX_ROTATED_FILES, MAX_MAX_ROTATED_FILES);
    Ok(OwoLoggingSettings {
        level,
        pixel_level,
        max_file_mb,
        max_rotated_files,
    })
}

/// Read `~/.config/owo/owo.toml` safely (rejecting symlinks, non-regular files, and oversized files).
///
/// Missing files return [`OwoLoggingSettings::default()`].
pub fn load_owo_logging_settings(path: &Path) -> Result<OwoLoggingSettings, DaemonError> {
    let raw = match read_regular_bounded_file(path)? {
        Some(bytes) => bytes,
        None => return Ok(OwoLoggingSettings::default()),
    };
    let text = String::from_utf8(raw)
        .map_err(|err| DaemonError::ConfigInvalid(format!("owo.toml utf-8 error: {err}")))?;
    parse_owo_logging_toml(&text)
}

/// Resolve effective `pixel` log level: `OWO_LOG` > `logging.services.pixel` > `logging.level` > `info`.
#[must_use]
pub fn resolve_pixel_log_level(
    env_override: Option<LogLevel>,
    settings: &OwoLoggingSettings,
) -> LogLevel {
    env_override
        .or(settings.pixel_level)
        .unwrap_or(settings.level)
}

/// Initialize the process-wide `owo_ctl::logging` singleton targeting service ID `"pixel"`.
///
/// Fails safe per `policies/logging.md` §5.1: if initialization fails, emits a single warning to
/// `stderr` and returns `None` so the daemon keeps running.
pub fn init_pixel_logger(
    owo_config_path: Option<&Path>,
    log_dir_override: Option<PathBuf>,
) -> Option<&'static OwoLogger> {
    let settings = match owo_config_path {
        Some(p) => match load_owo_logging_settings(p) {
            Ok(s) => s,
            Err(err) => {
                warn_sink_once(&format!("failed to read owo.toml [logging]: {err}"));
                OwoLoggingSettings::default()
            }
        },
        None => OwoLoggingSettings::default(),
    };

    let mut cfg = LoggerConfig::for_service(PIXEL_SERVICE_ID)
        .with_max_file_mb(settings.max_file_mb)
        .with_max_rotated_files(settings.max_rotated_files);
    cfg.level = settings.pixel_level.unwrap_or(settings.level);
    cfg.log_dir = log_dir_override;

    match OwoLogger::init_global(cfg) {
        Ok(logger) => Some(logger),
        Err(err) => {
            warn_sink_once(&format!("failed to initialize pixel JSONL logger: {err}"));
            None
        }
    }
}

/// Emit a structured JSONL event to `logger` (or the global logger when `None`), failing safe on I/O errors.
pub fn emit_to(
    logger: Option<&OwoLogger>,
    level: LogLevel,
    target: &str,
    event: &str,
    ctx: LogContext<'_>,
    fields: Map<String, Value>,
) {
    let active = match logger {
        Some(l) => l,
        None => match OwoLogger::global() {
            Some(g) => g,
            None => return,
        },
    };
    if let Err(err) = active.emit(level, target, event, ctx, fields) {
        warn_sink_once(&format!("pixel JSONL sink write error: {err}"));
    }
}

/// Emit a structured JSONL event to the process-wide global logger without correlation IDs.
pub fn log_global(level: LogLevel, target: &str, event: &str, fields: Map<String, Value>) {
    emit_to(None, level, target, event, LogContext::default(), fields);
}

/// Reload `logger`'s configured level from `owo_config_path` via [`OwoLogger::set_level`].
///
/// Returns `Some((old_level, new_level))` if the configured level changed. On read/parse error,
/// preserves the existing level and emits a structured `warn` event.
pub fn reload_level_from_owo_config(
    logger: &OwoLogger,
    owo_config_path: &Path,
    source: &str,
) -> Option<(LogLevel, LogLevel)> {
    let settings = match load_owo_logging_settings(owo_config_path) {
        Ok(s) => s,
        Err(err) => {
            emit_to(
                Some(logger),
                LogLevel::Warn,
                "pixel::logging",
                "logging.reload_failed",
                LogContext::default(),
                json_fields(json!({
                    "source": source,
                    "error_code": err.code(),
                })),
            );
            return None;
        }
    };
    let old_level = logger.level();
    let new_level = settings.pixel_level.unwrap_or(settings.level);
    if old_level == new_level {
        return None;
    }
    logger.set_level(new_level);
    emit_to(
        Some(logger),
        LogLevel::Info,
        "pixel::logging",
        "logging.level_reloaded",
        LogContext::default(),
        json_fields(json!({
            "source": source,
            "old_level": old_level.as_str(),
            "new_level": new_level.as_str(),
            "effective_level": logger.effective_level().as_str(),
        })),
    );
    Some((old_level, new_level))
}

/// Spawn a standalone `owo.toml` file watcher using `owo_ctl::DirWatcher` (`EVFILT_VNODE` on macOS,
/// polling fallback on Linux) that hot-reloads `[logging]` levels with zero restart.
pub fn spawn_owo_config_watcher(
    owo_config_path: PathBuf,
    logger: Option<Arc<OwoLogger>>,
    shutdown: Arc<AtomicBool>,
) -> Option<JoinHandle<()>> {
    thread::Builder::new()
        .name("owo-pixeld-logwatch".into())
        .spawn(move || {
            run_owo_config_watcher(&owo_config_path, logger.as_deref(), &shutdown);
        })
        .ok()
}

fn run_owo_config_watcher(
    owo_config_path: &Path,
    explicit_logger: Option<&OwoLogger>,
    shutdown: &AtomicBool,
) {
    let mut last_digest = file_digest(owo_config_path);
    let parent = owo_config_path.parent().map(Path::to_path_buf);
    let mut watcher: Option<DirWatcher> = parent.as_deref().and_then(|p| DirWatcher::new(p).ok());

    emit_to(
        explicit_logger,
        LogLevel::Debug,
        "pixel::watcher",
        "watcher.started",
        LogContext::default(),
        json_fields(json!({
            "kqueue_active": watcher.is_some(),
        })),
    );

    while !shutdown.load(Ordering::SeqCst) {
        if let Some(ref mut w) = watcher {
            if w.wait_change(Duration::from_millis(100)).is_err() {
                watcher = None;
            }
        } else {
            thread::sleep(Duration::from_millis(100));
            if let Some(ref p) = parent {
                watcher = DirWatcher::new(p).ok();
            }
        }
        if shutdown.load(Ordering::SeqCst) {
            break;
        }
        let current_digest = file_digest(owo_config_path);
        if current_digest != last_digest {
            last_digest = current_digest;
            emit_to(
                explicit_logger,
                LogLevel::Debug,
                "pixel::watcher",
                "watcher.config_changed",
                LogContext::default(),
                json_fields(json!({
                    "present": current_digest.is_some(),
                })),
            );
            let active = match explicit_logger {
                Some(l) => Some(l),
                None => OwoLogger::global(),
            };
            if let Some(active) = active {
                let _ = reload_level_from_owo_config(active, owo_config_path, "standalone_watcher");
            }
        }
    }
}

fn read_regular_bounded_file(path: &Path) -> Result<Option<Vec<u8>>, DaemonError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(DaemonError::Io(err)),
    };
    if meta.file_type().is_symlink() {
        return Err(DaemonError::PathRejected {
            reason: "owo_config_is_symlink",
        });
    }
    if !meta.is_file() {
        return Err(DaemonError::ConfigInvalid(
            "owo.toml path is not a regular file".into(),
        ));
    }
    if meta.len() > MAX_CONFIG_FILE_BYTES as u64 {
        return Err(DaemonError::LimitExceeded {
            kind: "owo_config_file_bytes",
            limit: MAX_CONFIG_FILE_BYTES,
            requested: usize::try_from(meta.len()).unwrap_or(usize::MAX),
        });
    }
    Ok(Some(fs::read(path)?))
}

fn file_digest(path: &Path) -> Option<[u8; 32]> {
    let bytes = read_regular_bounded_file(path).ok()??;
    Some(*blake3::hash(&bytes).as_bytes())
}

/// Convert a `serde_json::Value` object into a `Map<String, Value>` for structured logging fields.
#[must_use]
pub fn json_fields(val: Value) -> Map<String, Value> {
    match val {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

fn warn_sink_once(msg: &str) {
    if !SINK_WARNED.swap(true, Ordering::Relaxed) {
        eprintln!("owo-pixeld [LOGGING_WARN]: {msg}");
    }
}
