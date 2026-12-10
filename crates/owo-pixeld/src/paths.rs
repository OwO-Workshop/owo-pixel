//! Safe path validation, `0700` state directory enforcement, socket path resolution,
//! and strict workspace path canonicalization blocking `..`, NUL bytes, and symlink escapes.

use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use owo_pixel_io::resolve_confined_path;

use crate::error::DaemonError;

/// Maximum UTF-8 length of a `safePath` in `schemas/v1/pixel.schema.json`.
pub const MAX_SAFE_PATH_LEN: usize = 512;

/// Validate a string against `schemas/v1/pixel.schema.json#/$defs/safePath`.
pub fn validate_safe_path_str(raw: &str) -> Result<(), DaemonError> {
    if raw.len() < 2 || raw.len() > MAX_SAFE_PATH_LEN {
        return Err(DaemonError::PathRejected {
            reason: "safe_path_length_out_of_bounds",
        });
    }
    if !(raw.starts_with('/') || raw.starts_with("~/")) {
        return Err(DaemonError::PathRejected {
            reason: "safe_path_must_be_absolute_or_tilde",
        });
    }
    if raw.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return Err(DaemonError::PathRejected {
            reason: "control_char_in_path",
        });
    }
    if raw.ends_with('/') || raw.ends_with(' ') {
        return Err(DaemonError::PathRejected {
            reason: "trailing_slash_or_space",
        });
    }
    if raw.contains("//") {
        return Err(DaemonError::PathRejected {
            reason: "double_slash_in_path",
        });
    }
    if raw.split('/').any(|seg| seg == "..") {
        return Err(DaemonError::PathRejected {
            reason: "parent_traversal_not_allowed",
        });
    }
    Ok(())
}

/// Reject NUL bytes, ASCII control chars, or `..` traversal components in a filesystem [`Path`].
pub fn reject_traversal_or_control(path: &Path) -> Result<(), DaemonError> {
    let bytes = path.as_os_str().as_encoded_bytes();
    if bytes.is_empty() {
        return Err(DaemonError::PathRejected {
            reason: "empty_path",
        });
    }
    if bytes.iter().any(|&b| b < 0x20 || b == 0x7F) {
        return Err(DaemonError::PathRejected {
            reason: "control_char_in_path",
        });
    }
    for comp in path.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(DaemonError::PathRejected {
                reason: "parent_traversal_not_allowed",
            });
        }
    }
    Ok(())
}

/// Expand a leading `~/` against `$HOME` (if present), failing closed on unsafe syntax.
pub fn expand_tilde(raw: &str) -> Result<PathBuf, DaemonError> {
    validate_safe_path_str(raw)?;
    if let Some(rest) = raw.strip_prefix("~/") {
        let home = std::env::var_os("HOME").ok_or(DaemonError::PathRejected {
            reason: "missing_home_env",
        })?;
        let mut p = PathBuf::from(home);
        p.push(rest);
        Ok(p)
    } else {
        Ok(PathBuf::from(raw))
    }
}

/// Ensure `dir` exists as a non-symlink directory with mode `0700` (auto-tightening `0755`).
pub fn ensure_state_dir(dir: &Path) -> Result<PathBuf, DaemonError> {
    reject_traversal_or_control(dir)?;
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(DaemonError::PathRejected {
                    reason: "state_dir_is_symlink",
                });
            }
            if !meta.is_dir() {
                return Err(DaemonError::PathRejected {
                    reason: "state_dir_not_directory",
                });
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(dir)?;
            }
            #[cfg(not(unix))]
            {
                fs::create_dir_all(dir)?;
            }
        }
        Err(err) => return Err(DaemonError::Io(err)),
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = fs::symlink_metadata(dir)?;
        if meta.file_type().is_symlink() {
            return Err(DaemonError::PathRejected {
                reason: "state_dir_is_symlink",
            });
        }
        let mode = meta.permissions().mode() & 0o777;
        if mode != 0o700 {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        }
    }

    Ok(fs::canonicalize(dir)?)
}

/// Canonicalize `candidate` strictly inside one of `allowed_roots`, rejecting `..`,
/// NUL/control characters, symlink escapes, and targets outside every allowed root.
pub fn resolve_workspace_path(
    allowed_roots: &[PathBuf],
    candidate: &Path,
) -> Result<(PathBuf, PathBuf), DaemonError> {
    reject_traversal_or_control(candidate)?;
    if allowed_roots.is_empty() {
        return Err(DaemonError::PathRejected {
            reason: "no_allowed_export_roots_configured",
        });
    }

    let mut last_reason: &'static str = "outside_allowed_roots";
    for root in allowed_roots {
        match resolve_confined_path(root, candidate) {
            Ok(resolved) => {
                let canon_root = fs::canonicalize(root)?;
                return Ok((canon_root, resolved));
            }
            Err(owo_pixel_io::IoError::PathRejected { reason }) => {
                // Preserve high-signal security reasons (symlink/traversal) over generic outside-root.
                if reason != "outside_confined_root" {
                    return Err(DaemonError::PathRejected { reason });
                }
                last_reason = reason;
            }
            Err(owo_pixel_io::IoError::Io(ref err)) if err.kind() == ErrorKind::NotFound => {
                continue;
            }
            Err(other) => return Err(DaemonError::from(other)),
        }
    }

    Err(DaemonError::PathRejected {
        reason: last_reason,
    })
}

/// Default config path (`~/.config/owo/pixel.toml`).
pub fn default_config_path() -> Result<PathBuf, DaemonError> {
    expand_tilde("~/.config/owo/pixel.toml")
}

/// Default state directory (`~/Library/Application Support/owo/pixel`).
pub fn default_state_dir() -> Result<PathBuf, DaemonError> {
    expand_tilde("~/Library/Application Support/owo/pixel")
}

/// Default standalone control socket path (`~/Library/Application Support/owo/pixel/control.sock`).
pub fn default_control_socket_path() -> Result<PathBuf, DaemonError> {
    let dir = default_state_dir()?;
    Ok(dir.join("control.sock"))
}

/// Default confined workspace export root when `export.allowed_roots` is unset.
/// Resolves to the current working directory if accessible, non-root (`/` rejected), and safe.
#[must_use]
pub fn default_workspace_export_roots() -> Vec<PathBuf> {
    std::env::current_dir()
        .ok()
        .filter(|cwd| cwd.parent().is_some() && reject_traversal_or_control(cwd).is_ok())
        .map(|cwd| vec![cwd])
        .unwrap_or_default()
}
