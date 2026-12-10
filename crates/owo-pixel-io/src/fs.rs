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
    let mut components = relative.components().peekable();
    while let Some(comp) = components.next() {
        match comp {
            Component::CurDir => continue,
            Component::Normal(seg) => {
                curr.push(seg);
                let has_more = components
                    .clone()
                    .any(|next| !matches!(next, Component::CurDir));
                match fs::symlink_metadata(&curr) {
                    Ok(meta) => {
                        if meta.file_type().is_symlink() {
                            return Err(IoError::PathRejected {
                                reason: "symlink_not_allowed",
                            });
                        }
                        if has_more && !meta.is_dir() {
                            return Err(IoError::PathRejected {
                                reason: "parent_not_directory",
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

    let parent = match confined_root {
        Some(root) => ensure_confined_parent_dir(root, &target)?,
        None => {
            let p = match target.parent() {
                Some(p) if p.as_os_str().is_empty() => PathBuf::from("."),
                Some(p) => p.to_path_buf(),
                None => {
                    return Err(IoError::PathRejected {
                        reason: "missing_parent_directory",
                    });
                }
            };
            if !p.is_dir() {
                return Err(IoError::PathRejected {
                    reason: "parent_not_directory",
                });
            }
            p
        }
    };

    let (mut tmp_file, tmp_path) = create_unique_temp_file(&parent)?;
    let mut guard = TempFileGuard::new(tmp_path.clone());

    tmp_file.write_all(bytes)?;
    tmp_file.sync_all()?;
    drop(tmp_file);

    fs::rename(&tmp_path, &target)?;
    guard.disarm();

    // Best-effort directory fsync so the rename entry is durable across power loss.
    if let Ok(dir_handle) = File::open(&parent) {
        let _ = dir_handle.sync_all();
    }

    Ok(())
}

/// Atomically persist multiple `(path, bytes)` outputs together:
/// validates all target paths (and rejects duplicates) before creating confined subdirectories or
/// staging any temp files, then stages and fsyncs all temp files before performing the final
/// renames.
pub(crate) fn write_atomic_batch(
    items: &[(&Path, &[u8])],
    confined_root: Option<&Path>,
) -> Result<(), IoError> {
    use std::collections::BTreeSet;

    let mut targets: Vec<(PathBuf, PathBuf)> = Vec::with_capacity(items.len());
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
        if confined_root.is_none() && !parent.is_dir() {
            return Err(IoError::PathRejected {
                reason: "parent_not_directory",
            });
        }
        if !seen.insert(target.clone()) {
            return Err(IoError::PathRejected {
                reason: "duplicate_export_target_path",
            });
        }
        for (existing, _) in &targets {
            if target.starts_with(existing) || existing.starts_with(&target) {
                return Err(IoError::PathRejected {
                    reason: "conflicting_export_target_paths",
                });
            }
        }
        targets.push((target, parent));
    }

    if let Some(root) = confined_root {
        for (target, parent) in &mut targets {
            *parent = ensure_confined_parent_dir(root, target)?;
        }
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

/// Walk `target.parent()` strictly inside canonical `confined_root` component-by-component,
/// creating missing subdirectories while rejecting symlinks, non-directory ancestors, `..`
/// traversal, and escapes outside `confined_root`.
///
/// Assumes single-writer workspace confinement (no hostile local process racing directory swaps).
fn ensure_confined_parent_dir(confined_root: &Path, target: &Path) -> Result<PathBuf, IoError> {
    let root_canon = fs::canonicalize(confined_root)?;
    if !root_canon.is_dir() {
        return Err(IoError::PathRejected {
            reason: "confined_root_not_directory",
        });
    }

    let parent = target.parent().ok_or(IoError::PathRejected {
        reason: "missing_parent_directory",
    })?;
    let rel_parent = parent
        .strip_prefix(&root_canon)
        .map_err(|_| IoError::PathRejected {
            reason: "outside_confined_root",
        })?;

    let mut curr = root_canon;
    for comp in rel_parent.components() {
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
                        if !meta.is_dir() {
                            return Err(IoError::PathRejected {
                                reason: "parent_not_directory",
                            });
                        }
                    }
                    Err(err) if err.kind() == ErrorKind::NotFound => match fs::create_dir(&curr) {
                        Ok(()) => {}
                        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                            let meta = fs::symlink_metadata(&curr)?;
                            if meta.file_type().is_symlink() {
                                return Err(IoError::PathRejected {
                                    reason: "symlink_not_allowed",
                                });
                            }
                            if !meta.is_dir() {
                                return Err(IoError::PathRejected {
                                    reason: "parent_not_directory",
                                });
                            }
                        }
                        Err(e) => return Err(IoError::Io(e)),
                    },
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

    Ok(curr)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_test_dir(tag: &str) -> PathBuf {
        let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "owo_pixel_fs_test_{tag}_{}_{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create test root");
        dir
    }

    #[test]
    fn write_atomic_creates_missing_confined_subdirectories() {
        let root = unique_test_dir("single_subdir");
        let p1 = Path::new("exports/foo.png");
        write_atomic(p1, b"png-bytes", Some(&root)).expect("create exports/");
        assert_eq!(
            fs::read(root.join("exports/foo.png")).unwrap(),
            b"png-bytes"
        );

        let p2 = Path::new("exports/sub/deep/bar.png");
        write_atomic(p2, b"nested-bytes", Some(&root)).expect("create nested subdirs");
        assert_eq!(
            fs::read(root.join("exports/sub/deep/bar.png")).unwrap(),
            b"nested-bytes"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn write_atomic_batch_creates_missing_confined_subdirectories() {
        let root = unique_test_dir("batch_subdir");
        let a = Path::new("exports/clut/tex.png");
        let b = Path::new("exports/clut/tex.json");
        write_atomic_batch(&[(a, b"png"), (b, b"{}")], Some(&root))
            .expect("batch creates missing confined subdirs");
        assert_eq!(fs::read(root.join(a)).unwrap(), b"png");
        assert_eq!(fs::read(root.join(b)).unwrap(), b"{}");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn write_atomic_unconfined_missing_parent_still_fails_closed() {
        let root = unique_test_dir("unconfined_missing");
        let target = root.join("missing_dir/out.png");
        let err = write_atomic(&target, b"data", None).expect_err("unconfined missing parent");
        assert!(matches!(
            err,
            IoError::PathRejected {
                reason: "parent_not_directory"
            }
        ));
        assert!(!root.join("missing_dir").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn write_atomic_and_batch_reject_traversal_escape_and_file_parent() {
        let root = unique_test_dir("reject_paths");
        let outside = unique_test_dir("outside_escape");
        fs::write(root.join("not_a_dir"), b"file").expect("create regular file");

        // Regular file in parent path rejected (including with intermediate '.' segments)
        for bad in ["not_a_dir/out.png", "not_a_dir/./out.png"] {
            let err =
                write_atomic(Path::new(bad), b"x", Some(&root)).expect_err("file parent must fail");
            assert!(matches!(
                err,
                IoError::PathRejected {
                    reason: "parent_not_directory"
                }
            ));
        }

        // Batch rejects ancestor/descendant target conflicts before creating any directories
        let err = write_atomic_batch(
            &[
                (Path::new("exports/a"), b"a"),
                (Path::new("exports/a/b"), b"b"),
            ],
            Some(&root),
        )
        .expect_err("ancestor/descendant batch conflict must fail");
        assert!(matches!(
            err,
            IoError::PathRejected {
                reason: "conflicting_export_target_paths"
            }
        ));
        assert!(!root.join("exports").exists());

        // Traversal rejected
        let err = write_atomic(Path::new("exports/../escape.png"), b"x", Some(&root))
            .expect_err("traversal must fail");
        assert!(matches!(err, IoError::PathRejected { .. }));
        assert!(!root.join("exports").exists());

        // Absolute escape outside confined_root rejected
        let escaped = outside.join("escape.png");
        let err = write_atomic(&escaped, b"x", Some(&root)).expect_err("escape must fail");
        assert!(matches!(
            err,
            IoError::PathRejected {
                reason: "outside_confined_root"
            }
        ));

        // Batch rejects before creating any directory if second item fails
        let err = write_atomic_batch(
            &[
                (Path::new("exports/ok.png"), b"a"),
                (Path::new("not_a_dir/bad.json"), b"b"),
            ],
            Some(&root),
        )
        .expect_err("batch with invalid second parent must fail");
        assert!(matches!(
            err,
            IoError::PathRejected {
                reason: "parent_not_directory"
            }
        ));
        assert!(
            !root.join("exports").exists(),
            "batch must not create partial directories when validation fails"
        );

        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }

    #[cfg(unix)]
    #[test]
    fn write_atomic_and_batch_reject_symlinked_parent_directories() {
        use std::os::unix::fs::symlink;

        let root = unique_test_dir("symlink_parent");
        let outside = unique_test_dir("symlink_outside");
        symlink(&outside, root.join("exports")).expect("create symlink exports/");

        let err = write_atomic(Path::new("exports/out.png"), b"x", Some(&root))
            .expect_err("symlinked exports/ must fail");
        assert!(matches!(
            err,
            IoError::PathRejected {
                reason: "symlink_not_allowed"
            }
        ));
        assert!(!outside.join("out.png").exists());

        let err = write_atomic_batch(
            &[
                (Path::new("exports/nested/a.png"), b"a"),
                (Path::new("exports/nested/a.json"), b"b"),
            ],
            Some(&root),
        )
        .expect_err("batch under symlinked exports/ must fail");
        assert!(matches!(
            err,
            IoError::PathRejected {
                reason: "symlink_not_allowed"
            }
        ));
        assert!(!outside.join("nested").exists());

        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }
}
