use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use owo_pixel_core::Document;

use crate::{IoError, OpixDecodeLimits, OpixMetadata, OpixProject, decode_opix, encode_opix};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Validate and resolve `candidate` strictly inside `root`, failing closed on `..`, NUL bytes,
/// or any symlink component along the path inside `root`.
pub fn resolve_confined_path(root: &Path, candidate: &Path) -> Result<PathBuf, IoError> {
    reject_unsafe_path_syntax(root)?;
    reject_unsafe_path_syntax(candidate)?;

    let root_canon = fs::canonicalize(root)?;
    if !root_canon.is_dir() {
        return Err(IoError::PathRejected {
            reason: "confined_root_not_directory",
        });
    }

    let relative = if candidate.is_absolute() {
        if let Ok(rel) = candidate.strip_prefix(&root_canon) {
            rel
        } else if let Ok(rel) = candidate.strip_prefix(root) {
            rel
        } else {
            return Err(IoError::PathRejected {
                reason: "outside_confined_root",
            });
        }
    } else {
        candidate
    };

    let mut curr = root_canon.clone();
    for comp in relative.components() {
        match comp {
            Component::CurDir => continue,
            Component::Normal(seg) => {
                curr.push(seg);
                match fs::symlink_metadata(&curr) {
                    Ok(meta) => {
                        if meta.file_type().is_symlink() {
                            return Err(IoError::PathRejected {
                                reason: "symlink_not_allowed",
                            });
                        }
                    }
                    Err(err) if err.kind() == ErrorKind::NotFound => {}
                    Err(err) => return Err(IoError::Io(err)),
                }
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(IoError::PathRejected {
                    reason: "traversal_not_allowed",
                });
            }
        }
    }

    if curr == root_canon {
        return Err(IoError::PathRejected {
            reason: "target_is_root_directory",
        });
    }

    Ok(curr)
}

/// Atomically write `bytes` to `path` via `mktemp` (`0600`) -> `write_all` -> `fsync` -> `rename`.
///
/// If `confined_root` is `Some`, `path` is confined strictly inside that directory with symlink
/// and traversal rejection.
pub fn write_atomic(
    path: &Path,
    bytes: &[u8],
    confined_root: Option<&Path>,
) -> Result<(), IoError> {
    let target = resolve_target_path(path, confined_root)?;

    // Refuse to overwrite an existing symlink even in unconfined mode.
    match fs::symlink_metadata(&target) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(IoError::PathRejected {
                    reason: "target_is_symlink",
                });
            }
            if meta.is_dir() {
                return Err(IoError::PathRejected {
                    reason: "target_is_directory",
                });
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => return Err(IoError::Io(err)),
    }

    let parent = match target.parent() {
        Some(p) if p.as_os_str().is_empty() => Path::new("."),
        Some(p) => p,
        None => {
            return Err(IoError::PathRejected {
                reason: "missing_parent_directory",
            });
        }
    };
    if !parent.is_dir() {
        return Err(IoError::PathRejected {
            reason: "parent_not_directory",
        });
    }

    let (mut tmp_file, tmp_path) = create_unique_temp_file(parent)?;
    let mut guard = TempFileGuard::new(tmp_path.clone());

    tmp_file.write_all(bytes)?;
    tmp_file.sync_all()?;
    drop(tmp_file);

    fs::rename(&tmp_path, &target)?;
    guard.disarm();

    // Best-effort directory fsync so the rename entry is durable across power loss.
    if let Ok(dir_handle) = File::open(parent) {
        let _ = dir_handle.sync_all();
    }

    Ok(())
}

/// Atomically persist multiple `(path, bytes)` outputs together:
/// validates all target paths (and rejects duplicates) before staging any temp files, then stages
/// and fsyncs all temp files before performing the final renames.
pub(crate) fn write_atomic_batch(
    items: &[(&Path, &[u8])],
    confined_root: Option<&Path>,
) -> Result<(), IoError> {
    use std::collections::BTreeSet;

    let mut targets = Vec::with_capacity(items.len());
    let mut seen = BTreeSet::new();

    for &(path, _) in items {
        let target = resolve_target_path(path, confined_root)?;
        match fs::symlink_metadata(&target) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(IoError::PathRejected {
                        reason: "target_is_symlink",
                    });
                }
                if meta.is_dir() {
                    return Err(IoError::PathRejected {
                        reason: "target_is_directory",
                    });
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => return Err(IoError::Io(err)),
        }
        let parent = match target.parent() {
            Some(p) if p.as_os_str().is_empty() => PathBuf::from("."),
            Some(p) => p.to_path_buf(),
            None => {
                return Err(IoError::PathRejected {
                    reason: "missing_parent_directory",
                });
            }
        };
        if !parent.is_dir() {
            return Err(IoError::PathRejected {
                reason: "parent_not_directory",
            });
        }
        if !seen.insert(target.clone()) {
            return Err(IoError::PathRejected {
                reason: "duplicate_export_target_path",
            });
        }
        targets.push((target, parent));
    }

    let mut staged = Vec::with_capacity(items.len());
    for ((target, parent), &(_, bytes)) in targets.into_iter().zip(items.iter()) {
        let (mut tmp_file, tmp_path) = create_unique_temp_file(&parent)?;
        let guard = TempFileGuard::new(tmp_path.clone());
        tmp_file.write_all(bytes)?;
        tmp_file.sync_all()?;
        drop(tmp_file);
        staged.push((tmp_path, target, parent, guard));
    }

    let mut synced_dirs = BTreeSet::new();
    for (tmp_path, target, parent, mut guard) in staged {
        fs::rename(&tmp_path, &target)?;
        guard.disarm();
        if synced_dirs.insert(parent.clone())
            && let Ok(dir_handle) = File::open(&parent)
        {
            let _ = dir_handle.sync_all();
        }
    }

    Ok(())
}

/// Encode `(doc, metadata)` into canonical `.opix` bytes and persist atomically to `path`.
pub fn save_opix_atomic(
    path: &Path,
    doc: &Document,
    metadata: &OpixMetadata,
    confined_root: Option<&Path>,
) -> Result<(), IoError> {
    let bytes = encode_opix(doc, metadata)?;
    write_atomic(path, &bytes, confined_root)
}

/// Load and decode a `.opix` file from `path` with bounded read size and optional root confinement.
pub fn load_opix(
    path: &Path,
    limits: &OpixDecodeLimits,
    confined_root: Option<&Path>,
) -> Result<OpixProject, IoError> {
    let bytes = read_bounded(path, limits.max_file_bytes, confined_root)?;
    decode_opix(&bytes, limits)
}

/// Read a regular file with optional root confinement, symlink rejection, TOCTOU fd re-validation,
/// and a strict `max_file_bytes` cap before allocating.
pub(crate) fn read_bounded(
    path: &Path,
    max_file_bytes: usize,
    confined_root: Option<&Path>,
) -> Result<Vec<u8>, IoError> {
    let target = resolve_target_path(path, confined_root)?;
    let meta = fs::symlink_metadata(&target)?;
    if meta.file_type().is_symlink() {
        return Err(IoError::PathRejected {
            reason: "target_is_symlink",
        });
    }
    if !meta.is_file() {
        return Err(IoError::PathRejected {
            reason: "target_not_regular_file",
        });
    }
    if meta.len() > max_file_bytes as u64 {
        return Err(IoError::LimitExceeded {
            kind: "file_bytes",
            limit: max_file_bytes,
            requested: usize::try_from(meta.len()).unwrap_or(usize::MAX),
        });
    }

    let file = File::open(&target)?;
    // Re-validate opened file descriptor to close the lstat->open TOCTOU window.
    let opened_meta = file.metadata()?;
    if !opened_meta.is_file() {
        return Err(IoError::PathRejected {
            reason: "target_not_regular_file",
        });
    }
    if opened_meta.len() > max_file_bytes as u64 {
        return Err(IoError::LimitExceeded {
            kind: "file_bytes",
            limit: max_file_bytes,
            requested: usize::try_from(opened_meta.len()).unwrap_or(usize::MAX),
        });
    }
    let cap = usize::try_from(opened_meta.len())
        .unwrap_or(max_file_bytes)
        .min(max_file_bytes);
    let mut bytes = Vec::with_capacity(cap);
    let read_cap = (max_file_bytes as u64).saturating_add(1);
    file.take(read_cap).read_to_end(&mut bytes)?;
    if bytes.len() > max_file_bytes {
        return Err(IoError::LimitExceeded {
            kind: "file_bytes",
            limit: max_file_bytes,
            requested: bytes.len(),
        });
    }

    Ok(bytes)
}

fn resolve_target_path(path: &Path, confined_root: Option<&Path>) -> Result<PathBuf, IoError> {
    match confined_root {
        Some(root) => resolve_confined_path(root, path),
        None => {
            reject_unsafe_path_syntax(path)?;
            Ok(path.to_path_buf())
        }
    }
}

fn reject_unsafe_path_syntax(path: &Path) -> Result<(), IoError> {
    let raw = path.as_os_str().as_encoded_bytes();
    if raw.is_empty() {
        return Err(IoError::PathRejected {
            reason: "empty_path",
        });
    }
    if raw.contains(&0) {
        return Err(IoError::PathRejected {
            reason: "nul_byte_in_path",
        });
    }
    for comp in path.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(IoError::PathRejected {
                reason: "parent_traversal_not_allowed",
            });
        }
    }
    Ok(())
}

fn create_unique_temp_file(parent: &Path) -> Result<(File, PathBuf), IoError> {
    let pid = std::process::id();
    for _ in 0..64 {
        let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".opix.tmp.{pid}.{seq}"));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&candidate) {
            Ok(file) => return Ok((file, candidate)),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(IoError::Io(err)),
        }
    }
    Err(IoError::Io(std::io::Error::new(
        ErrorKind::AlreadyExists,
        "failed to allocate unique temp file after 64 attempts",
    )))
}

struct TempFileGuard {
    path: Option<PathBuf>,
}

impl TempFileGuard {
    const fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(ref path) = self.path {
            let _ = fs::remove_file(path);
        }
    }
}
