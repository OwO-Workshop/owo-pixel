//! Binary entrypoint for `libexec/owo-pixeld` (Zone B1 zero-network host daemon).

#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

use std::path::PathBuf;
use std::process::ExitCode;

use owo_pixel_io::OPIX_FORMAT_VERSION;
use owo_pixeld::config::PixelConfig;
use owo_pixeld::paths::{
    default_config_path, default_control_socket_path, default_state_dir,
    reject_traversal_or_control, resolve_workspace_path,
};
use owo_pixeld::takeover::HumanTakeoverLock;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Command {
    Version,
    Help,
    ValidateConfig(Option<PathBuf>),
    ProbeReject(String),
    Serve {
        config_path: Option<PathBuf>,
        socket_override: Option<PathBuf>,
        owod_override: Option<PathBuf>,
        state_dir_override: Option<PathBuf>,
        standalone: bool,
    },
}

fn parse_args<I>(mut args: I) -> Result<Command, String>
where
    I: Iterator<Item = String>,
{
    let mut config_path = None;
    let mut socket_override = None;
    let mut owod_override = None;
    let mut state_dir_override = None;
    let mut standalone = false;
    let mut validate_only = false;
    let mut saw_serve_flag = false;

    let Some(first) = args.next() else {
        return Ok(Command::Help);
    };

    if matches!(first.as_str(), "--version" | "-V") {
        return match args.next() {
            None => Ok(Command::Version),
            Some(extra) => Err(format!(
                "unexpected extra argument '{extra}' after '{first}'"
            )),
        };
    }
    if matches!(first.as_str(), "--help" | "-h") {
        return match args.next() {
            None => Ok(Command::Help),
            Some(extra) => Err(format!(
                "unexpected extra argument '{extra}' after '{first}'"
            )),
        };
    }

    let mut pending = Some(first);
    while let Some(arg) = pending.take().or_else(|| args.next()) {
        match arg.as_str() {
            "--serve" => saw_serve_flag = true,
            "--standalone" => {
                standalone = true;
                saw_serve_flag = true;
            }
            "--validate-config" => validate_only = true,
            "--config" => {
                let val = args.next().ok_or("--config requires a path argument")?;
                config_path = Some(PathBuf::from(val));
            }
            "--socket" => {
                let val = args.next().ok_or("--socket requires a path argument")?;
                socket_override = Some(PathBuf::from(val));
                saw_serve_flag = true;
            }
            "--owod-socket" => {
                let val = args
                    .next()
                    .ok_or("--owod-socket requires a path argument")?;
                owod_override = Some(PathBuf::from(val));
                saw_serve_flag = true;
            }
            "--state-dir" => {
                let val = args.next().ok_or("--state-dir requires a path argument")?;
                state_dir_override = Some(PathBuf::from(val));
                saw_serve_flag = true;
            }
            "--probe-reject" => {
                let kind = args.next().ok_or("--probe-reject requires a probe name")?;
                if let Some(extra) = args.next() {
                    return Err(format!(
                        "unexpected extra argument '{extra}' after '{kind}'"
                    ));
                }
                return Ok(Command::ProbeReject(kind));
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    if validate_only {
        return Ok(Command::ValidateConfig(config_path));
    }
    if saw_serve_flag || config_path.is_some() {
        return Ok(Command::Serve {
            config_path,
            socket_override,
            owod_override,
            state_dir_override,
            standalone,
        });
    }
    Ok(Command::Help)
}

fn usage() {
    println!(
        "owo-pixeld {} (opix v{})\n\
         Usage: owo-pixeld [--serve] [--config <path>] [--socket <path>] [--owod-socket <path>] \
         [--state-dir <path>] [--standalone] [--validate-config] [--version | --help]",
        env!("CARGO_PKG_VERSION"),
        OPIX_FORMAT_VERSION
    );
}

/// Self-contained fail-closed security boundary probes (exit non-zero when rejection succeeds).
fn run_probe_reject(kind: &str) -> ExitCode {
    use owo_pixel_core::ActorId;

    match kind {
        "agent-write-under-takeover" => {
            let mut lock = HumanTakeoverLock::new(30, true);
            if lock.engage(&ActorId::Human, 1_000, "pointer_down").is_err() {
                eprintln!("unexpected error engaging lock");
                return ExitCode::from(3);
            }
            let agent = match ActorId::agent("mcp-probe") {
                Ok(a) => a,
                Err(err) => {
                    eprintln!("unexpected actor error: {err:?}");
                    return ExitCode::from(3);
                }
            };
            match lock.check_write_allowed(&agent, 1_500) {
                Err(err) => {
                    eprintln!("rejected [{}]: {err}", err.code());
                    ExitCode::FAILURE
                }
                Ok(()) => ExitCode::SUCCESS,
            }
        }
        "agent-release-takeover" => {
            let mut lock = HumanTakeoverLock::new(30, true);
            let _ = lock.engage(&ActorId::Human, 1_000, "pointer_down");
            let agent = match ActorId::agent("mcp-probe") {
                Ok(a) => a,
                Err(err) => {
                    eprintln!("unexpected actor error: {err:?}");
                    return ExitCode::from(3);
                }
            };
            match lock.release(&agent, 1_500) {
                Err(err) => {
                    eprintln!("rejected [{}]: {err}", err.code());
                    ExitCode::FAILURE
                }
                Ok(_) => ExitCode::SUCCESS,
            }
        }
        "oversized-frame" => {
            #[cfg(unix)]
            {
                let oversized = (owo_pixeld::ctl::MAX_FRAME_BYTES as u32) + 1;
                match owo_pixeld::ctl::validate_frame_len(
                    oversized,
                    owo_pixeld::ctl::MAX_FRAME_BYTES,
                ) {
                    Err(err) => {
                        eprintln!("rejected [FRAME_TOO_LARGE]: {err}");
                        ExitCode::FAILURE
                    }
                    Ok(_) => ExitCode::SUCCESS,
                }
            }
            #[cfg(not(unix))]
            {
                eprintln!("rejected [FRAME_TOO_LARGE]: unsupported platform");
                ExitCode::FAILURE
            }
        }
        "path-traversal" => {
            let roots = vec![PathBuf::from("/tmp")];
            match resolve_workspace_path(&roots, std::path::Path::new("../etc/passwd")) {
                Err(err) => {
                    eprintln!("rejected [{}]: {err}", err.code());
                    ExitCode::FAILURE
                }
                Ok(_) => ExitCode::SUCCESS,
            }
        }
        other => {
            eprintln!("owo-pixeld: unknown probe '{other}'");
            ExitCode::from(2)
        }
    }
}

fn main() -> ExitCode {
    match parse_args(std::env::args().skip(1)) {
        Ok(Command::Version) => {
            println!("owo-pixeld {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Ok(Command::Help) => {
            usage();
            ExitCode::SUCCESS
        }
        Ok(Command::ProbeReject(kind)) => run_probe_reject(&kind),
        Ok(Command::ValidateConfig(cfg_override)) => {
            let path = match cfg_override {
                Some(p) => {
                    if let Err(err) = reject_traversal_or_control(&p) {
                        eprintln!("owo-pixeld [{}]: {err}", err.code());
                        return ExitCode::FAILURE;
                    }
                    p
                }
                None => match default_config_path() {
                    Ok(p) => p,
                    Err(err) => {
                        eprintln!("owo-pixeld [{}]: {err}", err.code());
                        return ExitCode::FAILURE;
                    }
                },
            };
            match PixelConfig::load_from_file(&path) {
                Ok(_) => {
                    println!("valid: {}", path.display());
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("owo-pixeld [{}]: {err}", err.code());
                    ExitCode::FAILURE
                }
            }
        }
        Ok(Command::Serve {
            config_path,
            socket_override,
            owod_override,
            state_dir_override,
            standalone,
        }) => serve_daemon(
            config_path,
            socket_override,
            owod_override,
            state_dir_override,
            standalone,
        ),
        Err(msg) => {
            eprintln!("owo-pixeld: {msg}");
            ExitCode::from(2)
        }
    }
}

#[cfg(unix)]
fn serve_daemon(
    config_path: Option<PathBuf>,
    socket_override: Option<PathBuf>,
    owod_override: Option<PathBuf>,
    state_dir_override: Option<PathBuf>,
    standalone: bool,
) -> ExitCode {
    use owo_pixeld::control::{DaemonOptions, DaemonServer};
    use owo_pixeld::paths::expand_tilde;

    let cfg_path = match config_path {
        Some(p) => {
            if let Err(err) = reject_traversal_or_control(&p) {
                eprintln!("owo-pixeld [{}]: {err}", err.code());
                return ExitCode::FAILURE;
            }
            p
        }
        None => match default_config_path() {
            Ok(p) => p,
            Err(err) => {
                eprintln!("owo-pixeld [{}]: {err}", err.code());
                return ExitCode::FAILURE;
            }
        },
    };
    let config = match PixelConfig::load_or_default(&cfg_path) {
        Ok(c) => c,
        Err(err) => {
            eprintln!("owo-pixeld [{}]: {err}", err.code());
            return ExitCode::FAILURE;
        }
    };
    let state_dir = match state_dir_override {
        Some(d) => d,
        None => match default_state_dir() {
            Ok(d) => d,
            Err(err) => {
                eprintln!("owo-pixeld [{}]: {err}", err.code());
                return ExitCode::FAILURE;
            }
        },
    };
    let control_socket_path = match socket_override {
        Some(p) => p,
        None => match default_control_socket_path() {
            Ok(p) => p,
            Err(err) => {
                eprintln!("owo-pixeld [{}]: {err}", err.code());
                return ExitCode::FAILURE;
            }
        },
    };
    let owod_socket_path = if standalone {
        None
    } else {
        owod_override.or_else(|| expand_tilde("~/Library/Application Support/owo/owod.sock").ok())
    };

    let opts = DaemonOptions {
        config,
        state_dir,
        control_socket_path,
        owod_socket_path,
        allowed_roots_override: None,
    };
    match DaemonServer::bind(opts).and_then(DaemonServer::serve) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("owo-pixeld [{}]: {err}", err.code());
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(unix))]
fn serve_daemon(
    _config_path: Option<PathBuf>,
    _socket_override: Option<PathBuf>,
    _owod_override: Option<PathBuf>,
    _state_dir_override: Option<PathBuf>,
    _standalone: bool,
) -> ExitCode {
    eprintln!("owo-pixeld: AF_UNIX host daemon requires a Unix platform");
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    use super::*;
    use owo_pixel_core::CanvasSize;
    use owo_pixel_procgen::wrap_point;

    fn run_parse(items: &[&str]) -> Result<Command, String> {
        parse_args(items.iter().map(|s| (*s).to_string()))
    }

    #[test]
    fn parses_known_flags_and_rejects_extra_or_unknown_args() {
        assert_eq!(run_parse(&[]), Ok(Command::Help));
        assert_eq!(run_parse(&["--help"]), Ok(Command::Help));
        assert_eq!(run_parse(&["--version"]), Ok(Command::Version));
        assert!(run_parse(&["--bogus"]).is_err());
        assert!(run_parse(&["--version", "--bogus"]).is_err());
        assert!(run_parse(&["--help", "extra"]).is_err());
    }

    #[test]
    fn links_core_and_procgen_determinism_crates() {
        let size = CanvasSize::new(64, 64).expect("64x64 is valid");
        assert_eq!(wrap_point(-1, 64, size), (63, 0));
    }
}
