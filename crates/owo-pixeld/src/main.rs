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
    default_config_path, default_control_socket_path, default_state_dir, expand_tilde,
    reject_traversal_or_control,
};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Command {
    Version,
    Help,
    ValidateConfig(Option<PathBuf>),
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

/// Resolve `control.sock` precedence: `--socket` -> `config.control_socket_path` -> default.
fn resolve_control_socket(
    socket_override: Option<PathBuf>,
    config: &PixelConfig,
) -> Result<PathBuf, owo_pixeld::error::DaemonError> {
    if let Some(p) = socket_override {
        reject_traversal_or_control(&p)?;
        return Ok(p);
    }
    if let Some(ref cfg_sock) = config.control_socket_path {
        return expand_tilde(cfg_sock);
    }
    default_control_socket_path()
}

/// Resolve `owod.sock` precedence per `SPEC.md` §2.1: `--owod-socket` -> `$OWO_CTL_SOCK` ->
/// `$OWO_RUNTIME_DIR/owod.sock` -> default.
#[cfg(unix)]
fn resolve_owod_socket(owod_override: Option<PathBuf>) -> Option<PathBuf> {
    if let Some(p) = owod_override {
        return reject_traversal_or_control(&p).ok().map(|()| p);
    }
    if let Ok(env_sock) = std::env::var("OWO_CTL_SOCK")
        && !env_sock.is_empty()
    {
        let p = PathBuf::from(env_sock);
        return reject_traversal_or_control(&p).ok().map(|()| p);
    }
    if let Ok(rt_dir) = std::env::var("OWO_RUNTIME_DIR")
        && !rt_dir.is_empty()
    {
        let p = PathBuf::from(rt_dir).join("owod.sock");
        return reject_traversal_or_control(&p).ok().map(|()| p);
    }
    expand_tilde("~/Library/Application Support/owo/owod.sock").ok()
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
        Some(d) => {
            if let Err(err) = reject_traversal_or_control(&d) {
                eprintln!("owo-pixeld [{}]: {err}", err.code());
                return ExitCode::FAILURE;
            }
            d
        }
        None => match default_state_dir() {
            Ok(d) => d,
            Err(err) => {
                eprintln!("owo-pixeld [{}]: {err}", err.code());
                return ExitCode::FAILURE;
            }
        },
    };
    let control_socket_path = match resolve_control_socket(socket_override, &config) {
        Ok(p) => p,
        Err(err) => {
            eprintln!("owo-pixeld [{}]: {err}", err.code());
            return ExitCode::FAILURE;
        }
    };
    let owod_socket_path = if standalone {
        None
    } else {
        resolve_owod_socket(owod_override)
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
    fn control_socket_uses_config_when_cli_flag_omitted() {
        let cfg = PixelConfig {
            control_socket_path: Some("/tmp/custom-pixel.sock".into()),
            ..PixelConfig::default()
        };
        assert_eq!(
            resolve_control_socket(None, &cfg).expect("resolve from config"),
            PathBuf::from("/tmp/custom-pixel.sock")
        );
        assert_eq!(
            resolve_control_socket(Some(PathBuf::from("/tmp/cli.sock")), &cfg)
                .expect("cli overrides config"),
            PathBuf::from("/tmp/cli.sock")
        );
        assert!(resolve_control_socket(Some(PathBuf::from("../escape.sock")), &cfg).is_err());
    }

    #[test]
    fn links_core_and_procgen_determinism_crates() {
        let size = CanvasSize::new(64, 64).expect("64x64 is valid");
        assert_eq!(wrap_point(-1, 64, size), (63, 0));
    }
}
