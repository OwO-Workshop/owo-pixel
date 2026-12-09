//! Local Zone B1 zero-network host daemon (`libexec/owo-pixeld`) for OwO Pixel.

use std::process::ExitCode;

use owo_pixel_io::OPIX_FORMAT_VERSION;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Command {
    Version,
    Help,
}

fn parse_args<I>(mut args: I) -> Result<Command, String>
where
    I: Iterator<Item = String>,
{
    match (args.next().as_deref(), args.next()) {
        (Some("--version" | "-V"), None) => Ok(Command::Version),
        (Some("--help" | "-h") | None, None) => Ok(Command::Help),
        (Some(flag), Some(extra)) => Err(format!(
            "unexpected extra argument '{extra}' after '{flag}'"
        )),
        (Some(flag), None) => Err(format!("unknown argument: {flag}")),
        (None, Some(_)) => unreachable!("iterator yielded Some after None"),
    }
}

fn usage() {
    println!(
        "owo-pixeld {} (opix v{})\nUsage: owo-pixeld [--version | --help]",
        env!("CARGO_PKG_VERSION"),
        OPIX_FORMAT_VERSION
    );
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
        Err(msg) => {
            eprintln!("owo-pixeld: {msg}");
            ExitCode::from(2)
        }
    }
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
