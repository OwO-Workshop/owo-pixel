//! Structured JSONL logging integration for `owo-pixeld` backed by `owo_ctl::logging`
//! (`policies/logging.md`, `ADR-0002`).
//!
//! - Service ID: `"pixel"` (`~/Library/Logs/OwO/pixel.jsonl`, `0700` dir / `0600` file, `O_NOFOLLOW`).
//! - Level precedence: `OWO_LOG` > `logging.services.pixel` > `logging.level` > `info`.
//! - Live hot reload via `owod` `config.changed` notifications and standalone `owo.toml` watcher.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime};

use owo_ctl::DirWatcher;
use owo_ctl::logging::{
    DEFAULT_MAX_FILE_MB, DEFAULT_MAX_ROTATED_FILES, LogContext, LogLevel, LoggerConfig, OwoLogger,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::abilities::PIXEL_SERVICE_ID;
use crate::config::MAX_CONFIG_FILE_BYTES;
use crate::error::DaemonError;
use crate::paths::expand_tilde;

static SINK_WARNED: AtomicBool = AtomicBool::new(false);
static CONFIG_WARNED: AtomicBool = AtomicBool::new(false);
static RELOAD_LOCK: Mutex<()> = Mutex::new(());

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
    Ok(OwoLoggingSettings {
        level: section.level.unwrap_or(LogLevel::Info),
        pixel_level: section.services.get(PIXEL_SERVICE_ID).copied(),
        max_file_mb: section.max_file_mb.unwrap_or(DEFAULT_MAX_FILE_MB),
        max_rotated_files: section
            .max_rotated_files
            .unwrap_or(DEFAULT_MAX_ROTATED_FILES),
    })
}

/// Read `~/.config/owo/owo.toml` safely (`O_NOFOLLOW`, regular file, bounded to `64 KiB`).
///
/// Missing files return [`OwoLoggingSettings::default()`].
pub fn load_owo_logging_settings(path: &Path) -> Result<OwoLoggingSettings, DaemonError> {
    let Some(raw) = read_regular_bounded_file(path)? else {
        return Ok(OwoLoggingSettings::default());
    };
    let text = String::from_utf8(raw)
        .map_err(|err| DaemonError::ConfigInvalid(format!("owo.toml utf-8 error: {err}")))?;
    parse_owo_logging_toml(&text)
}

/// Initialize the process-wide `owo_ctl::logging` singleton targeting service ID `"pixel"`.
///
/// Fails safe per `policies/logging.md` §5.1: if initialization fails, emits a single warning to
/// `stderr` and keeps the daemon running.
pub fn init_pixel_logger(owo_config_path: Option<&Path>) {
    let settings = match owo_config_path {
        Some(p) => match load_owo_logging_settings(p) {
            Ok(s) => s,
            Err(err) => {
                warn_config_once(&format!("failed to read owo.toml [logging]: {err}"));
                OwoLoggingSettings::default()
            }
        },
        None => OwoLoggingSettings::default(),
    };

    let mut cfg = LoggerConfig::for_service(PIXEL_SERVICE_ID)
        .with_max_file_mb(settings.max_file_mb)
        .with_max_rotated_files(settings.max_rotated_files);
    cfg.level = settings.pixel_level.unwrap_or(settings.level);

    if let Err(err) = OwoLogger::init_global(cfg) {
        warn_sink_once(&format!("failed to initialize pixel JSONL logger: {err}"));
    }
}

/// Resolve an explicit logger or fall back to the process-wide global logger.
#[must_use]
pub fn resolve_active_logger(logger: Option<&OwoLogger>) -> Option<&OwoLogger> {
    match logger {
        Some(l) => Some(l),
        None => OwoLogger::global(),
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
    let Some(active) = resolve_active_logger(logger) else {
        return;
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
/// Serialized via `RELOAD_LOCK` so concurrent `owod` and standalone reloads cannot clobber newer
/// levels. On read/parse error, preserves the existing level and emits a structured `warn` event.
pub fn reload_level_from_owo_config(
    logger: &OwoLogger,
    owo_config_path: &Path,
    source: &str,
) -> Option<(LogLevel, LogLevel)> {
    let _guard = RELOAD_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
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

    let emit_reloaded = |effective: LogLevel| {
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
                "effective_level": effective.as_str(),
            })),
        );
    };

    if new_level.allows(LogLevel::Info) {
        logger.set_level(new_level);
        emit_reloaded(logger.effective_level());
    } else {
        // Emit before raising the filter above Info so transitions to warn/error/off are audited.
        let projected_effective = if logger.effective_level() != old_level {
            logger.effective_level()
        } else {
            new_level
        };
        emit_reloaded(projected_effective);
        logger.set_level(new_level);
    }
    Some((old_level, new_level))
}

/// Spawn a standalone `owo.toml` file watcher using `owo_ctl::DirWatcher` (`EVFILT_VNODE` on macOS,
/// polling fallback on Linux) that hot-reloads `[logging]` levels when `owod` is not connected.
pub fn spawn_owo_config_watcher(
    owo_config_path: PathBuf,
    logger: Option<Arc<OwoLogger>>,
    owod_connected: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
) -> Option<JoinHandle<()>> {
    let log_for_err = logger.clone();
    match thread::Builder::new()
        .name("owo-pixeld-logwatch".into())
        .spawn(move || {
            run_owo_config_watcher(
                &owo_config_path,
                logger.as_deref(),
                &owod_connected,
                &shutdown,
            );
        }) {
        Ok(handle) => Some(handle),
        Err(err) => {
            emit_to(
                log_for_err.as_deref(),
                LogLevel::Warn,
                "pixel::watcher",
                "watcher.spawn_failed",
                LogContext::default(),
                json_fields(json!({ "io_kind": format!("{:?}", err.kind()) })),
            );
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ConfigFileState {
    Missing,
    Present([u8; 32]),
    Error(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileMetaStamp {
    ino: u64,
    len: u64,
    modified: Option<SystemTime>,
    is_symlink: bool,
}

fn stat_stamp(path: &Path) -> Option<FileMetaStamp> {
    let meta = fs::symlink_metadata(path).ok()?;
    Some(FileMetaStamp {
        ino: meta.ino(),
        len: meta.len(),
        modified: meta.modified().ok(),
        is_symlink: meta.file_type().is_symlink(),
    })
}

fn probe_config_state(path: &Path) -> ConfigFileState {
    match read_regular_bounded_file(path) {
        Ok(None) => ConfigFileState::Missing,
        Ok(Some(bytes)) => ConfigFileState::Present(*blake3::hash(&bytes).as_bytes()),
        Err(err) => ConfigFileState::Error(err.code()),
    }
}

fn run_owo_config_watcher(
    owo_config_path: &Path,
    explicit_logger: Option<&OwoLogger>,
    owod_connected: &AtomicBool,
    shutdown: &AtomicBool,
) {
    let mut last_state = probe_config_state(owo_config_path);
    let mut last_stamp = stat_stamp(owo_config_path);
    let mut was_owod_connected = owod_connected.load(Ordering::Relaxed);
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
        let dir_changed = if let Some(ref mut w) = watcher {
            match w.wait_change(Duration::from_millis(100)) {
                Ok(changed) => changed,
                Err(_) => {
                    watcher = None;
                    true
                }
            }
        } else {
            thread::sleep(Duration::from_millis(100));
            if let Some(ref p) = parent {
                watcher = DirWatcher::new(p).ok();
            }
            true
        };
        if shutdown.load(Ordering::SeqCst) {
            break;
        }
        let connected = owod_connected.load(Ordering::Relaxed);
        if connected {
            was_owod_connected = true;
            continue;
        }
        let reconnected_standalone = was_owod_connected;
        was_owod_connected = false;

        let current_stamp = stat_stamp(owo_config_path);
        if !dir_changed && !reconnected_standalone && current_stamp == last_stamp {
            continue;
        }
        last_stamp = current_stamp;

        let current_state = probe_config_state(owo_config_path);
        if current_state != last_state || reconnected_standalone {
            last_state = current_state.clone();
            emit_to(
                explicit_logger,
                LogLevel::Debug,
                "pixel::watcher",
                "watcher.config_changed",
                LogContext::default(),
                json_fields(json!({
                    "present": matches!(current_state, ConfigFileState::Present(_)),
                })),
            );
            if let Some(active) = resolve_active_logger(explicit_logger) {
                let _ = reload_level_from_owo_config(active, owo_config_path, "standalone_watcher");
            }
        }
    }
}

fn read_regular_bounded_file(path: &Path) -> Result<Option<Vec<u8>>, DaemonError> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
    {
        Ok(f) => f,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) if err.raw_os_error() == Some(libc::ELOOP) => {
            return Err(DaemonError::PathRejected {
                reason: "owo_config_is_symlink",
            });
        }
        Err(err) => return Err(DaemonError::Io(err)),
    };
    let meta = file.metadata()?;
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
    let mut buf = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    file.take((MAX_CONFIG_FILE_BYTES as u64) + 1)
        .read_to_end(&mut buf)?;
    if buf.len() > MAX_CONFIG_FILE_BYTES {
        return Err(DaemonError::LimitExceeded {
            kind: "owo_config_file_bytes",
            limit: MAX_CONFIG_FILE_BYTES,
            requested: buf.len(),
        });
    }
    Ok(Some(buf))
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

fn warn_config_once(msg: &str) {
    if !CONFIG_WARNED.swap(true, Ordering::Relaxed) {
        eprintln!("owo-pixeld [LOGGING_CONFIG_WARN]: {msg}");
    }
}
