//! Kernel peer-credential verification (`getpeereid()` + `LOCAL_PEERTOKEN` on macOS;
//! `SO_PEERCRED` on Linux) and `0600` `AF_UNIX` socket helpers.
//!
//! All `unsafe` FFI calls for `owo-pixeld` are isolated strictly in this module.

#![allow(unsafe_code)]

use std::fs;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;

use crate::error::DaemonError;

/// Maximum `sockaddr_un.sun_path` length minus trailing NUL byte (`SPEC.md` §2.1).
pub const MAX_SUN_PATH_BYTES: usize = 103;

/// 32-byte macOS Mach `audit_token_t` (`[u32; 8]`).
pub type AuditToken = [u32; 8];

/// Sentinel invalid Mach audit token rejected fail-closed.
pub const INVALID_AUDIT_TOKEN: AuditToken = [u32::MAX; 8];

/// Kernel-verified peer identity bound to an `AF_UNIX` connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedPeer {
    pub euid: u32,
    pub egid: u32,
    pub pid: i32,
    pub audit_token: Option<AuditToken>,
}

/// Validate a 32-byte Mach `audit_token_t` fail-closed against expected `euid`, `egid`, and `pid`.
///
/// Mach `audit_token_t` word layout (Darwin `<bsm/audit.h>`):
/// `[auid, euid, egid, ruid, rgid, pid, asid, pidversion]`.
pub fn validate_audit_token_fields(
    audit_token: &AuditToken,
    expected_euid: u32,
    expected_egid: Option<u32>,
    expected_pid: Option<i32>,
) -> Result<(), DaemonError> {
    if audit_token.iter().all(|&w| w == 0) {
        return Err(DaemonError::InvalidParams(
            "rejected all-zero LOCAL_PEERTOKEN audit token".into(),
        ));
    }
    if *audit_token == INVALID_AUDIT_TOKEN {
        return Err(DaemonError::InvalidParams(
            "rejected INVALID_AUDIT_TOKEN".into(),
        ));
    }
    let tok_euid = audit_token[1];
    let tok_egid = audit_token[2];
    let tok_pid = audit_token[5] as i32;
    if tok_euid != expected_euid {
        return Err(DaemonError::InvalidParams(format!(
            "audit_token euid {tok_euid} != expected {expected_euid}"
        )));
    }
    if let Some(egid) = expected_egid
        && tok_egid != egid
    {
        return Err(DaemonError::InvalidParams(format!(
            "audit_token egid {tok_egid} != expected {egid}"
        )));
    }
    if let Some(pid) = expected_pid
        && tok_pid != pid
    {
        return Err(DaemonError::InvalidParams(format!(
            "audit_token pid {tok_pid} != expected {pid}"
        )));
    }
    Ok(())
}

/// Current process effective UID (`geteuid(2)`).
#[must_use]
pub fn current_euid() -> u32 {
    // SAFETY: `geteuid` is always safe to call and has no preconditions.
    unsafe { libc::geteuid() }
}

/// Set `SO_NOSIGPIPE` on macOS so writes to a closed peer return `EPIPE` instead of `SIGPIPE`.
pub fn set_nosigpipe(stream: &UnixStream) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        let on: libc::c_int = 1;
        // SAFETY: `stream` owns a valid open socket fd; `on` is a valid `c_int`.
        let rc = unsafe {
            libc::setsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_NOSIGPIPE,
                (&raw const on).cast::<libc::c_void>(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            )
        };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = stream;
    }
    Ok(())
}

/// Verify same-UID kernel credentials on an accepted/connected `AF_UNIX` stream.
///
/// - macOS: `getpeereid(2)` + `LOCAL_PEERPID` + `LOCAL_PEERTOKEN` (`audit_token_t`).
/// - Linux: `SO_PEERCRED` (`libc::ucred`).
pub fn verify_peer(stream: &UnixStream) -> Result<VerifiedPeer, DaemonError> {
    let my_euid = current_euid();
    let fd = stream.as_raw_fd();

    #[cfg(target_os = "macos")]
    {
        let mut peer_euid: libc::uid_t = u32::MAX;
        let mut peer_egid: libc::gid_t = u32::MAX;
        // SAFETY: `fd` is a valid open AF_UNIX socket and out pointers are valid stack locals.
        let rc = unsafe { libc::getpeereid(fd, &mut peer_euid, &mut peer_egid) };
        if rc != 0 {
            return Err(DaemonError::Io(io::Error::last_os_error()));
        }
        if peer_euid != my_euid {
            return Err(DaemonError::InvalidParams(format!(
                "peer euid {peer_euid} != daemon euid {my_euid}"
            )));
        }

        // `LOCAL_PEERPID` (0x002) and `LOCAL_PEERTOKEN` (0x006) at `SOL_LOCAL` (0).
        const SOL_LOCAL: libc::c_int = 0;
        const LOCAL_PEERPID: libc::c_int = 0x002;
        const LOCAL_PEERTOKEN: libc::c_int = 0x006;

        let mut peer_pid: libc::pid_t = 0;
        let mut pid_len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
        // SAFETY: valid socket fd and properly sized output buffer.
        let pid_rc = unsafe {
            libc::getsockopt(
                fd,
                SOL_LOCAL,
                LOCAL_PEERPID,
                (&raw mut peer_pid).cast::<libc::c_void>(),
                &mut pid_len,
            )
        };
        if pid_rc != 0 || peer_pid <= 0 {
            return Err(DaemonError::Io(io::Error::last_os_error()));
        }

        let mut token: AuditToken = [0u32; 8];
        let mut tok_len = std::mem::size_of::<AuditToken>() as libc::socklen_t;
        // SAFETY: valid socket fd and 32-byte `audit_token_t` buffer.
        let tok_rc = unsafe {
            libc::getsockopt(
                fd,
                SOL_LOCAL,
                LOCAL_PEERTOKEN,
                (&raw mut token).cast::<libc::c_void>(),
                &mut tok_len,
            )
        };
        if tok_rc != 0 || tok_len as usize != std::mem::size_of::<AuditToken>() {
            return Err(DaemonError::Io(io::Error::last_os_error()));
        }
        validate_audit_token_fields(&token, peer_euid, Some(peer_egid), Some(peer_pid))?;

        Ok(VerifiedPeer {
            euid: peer_euid,
            egid: peer_egid,
            pid: peer_pid,
            audit_token: Some(token),
        })
    }

    #[cfg(target_os = "linux")]
    {
        let mut cred = libc::ucred {
            pid: 0,
            uid: u32::MAX,
            gid: u32::MAX,
        };
        let mut cred_len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: valid socket fd and `libc::ucred` output buffer.
        let rc = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&raw mut cred).cast::<libc::c_void>(),
                &mut cred_len,
            )
        };
        if rc != 0 || cred_len as usize != std::mem::size_of::<libc::ucred>() {
            return Err(DaemonError::Io(io::Error::last_os_error()));
        }
        if cred.uid != my_euid {
            return Err(DaemonError::InvalidParams(format!(
                "peer uid {} != daemon euid {my_euid}",
                cred.uid
            )));
        }
        if cred.pid <= 0 {
            return Err(DaemonError::InvalidParams("invalid peer pid".into()));
        }
        Ok(VerifiedPeer {
            euid: cred.uid,
            egid: cred.gid,
            pid: cred.pid,
            audit_token: None,
        })
    }
}

/// Bind a `0600` `AF_UNIX` listener at `path`, enforcing `SUN_LEN <= 103` and rejecting symlinks.
pub fn bind_secure_unix_listener(path: &Path) -> Result<UnixListener, DaemonError> {
    let raw = path.as_os_str().as_encoded_bytes();
    if raw.is_empty() || raw.len() > MAX_SUN_PATH_BYTES {
        return Err(DaemonError::PathRejected {
            reason: "sun_path_length_exceeded",
        });
    }
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(DaemonError::PathRejected {
                reason: "socket_path_is_symlink",
            });
        }
        let _ = fs::remove_file(path);
    }
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}
