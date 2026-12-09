use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

use owo_pixel_core::{CanvasSize, ColorMode, Document};
use owo_pixel_io::{AsepriteDecodeLimits, load_aseprite, save_aseprite_atomic};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("decode-file") if args.len() == 3 || args.len() == 4 => {
            let path = PathBuf::from(&args[2]);
            let mut limits = AsepriteDecodeLimits::default();
            if let Some(raw_cap) = args.get(3) {
                match raw_cap.parse::<usize>() {
                    Ok(cap) => limits.max_decompressed_cel_bytes = cap,
                    Err(err) => {
                        eprintln!("INVALID_CAP: {err}");
                        return ExitCode::from(2);
                    }
                }
            }
            match load_aseprite(&path, &limits, None) {
                Ok(out) => {
                    println!(
                        "OK {}x{} layers={} frames={} warnings={}",
                        out.document.size().width(),
                        out.document.size().height(),
                        out.document.layer_count(),
                        out.document.frames().len(),
                        out.warnings.len()
                    );
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("REJECTED: {err}");
                    ExitCode::from(1)
                }
            }
        }
        Some("save-confined") if args.len() == 4 => {
            let root = PathBuf::from(&args[2]);
            let candidate = PathBuf::from(&args[3]);
            let doc =
                match Document::new(CanvasSize::new(16, 16).expect("16x16"), ColorMode::Rgba32) {
                    Ok(d) => d,
                    Err(err) => {
                        eprintln!("ERROR: {err:?}");
                        return ExitCode::from(1);
                    }
                };
            match save_aseprite_atomic(&candidate, &doc, Some(&root)) {
                Ok(()) => {
                    println!("SAVED");
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("REJECTED: {err}");
                    ExitCode::from(1)
                }
            }
        }
        _ => {
            eprintln!(
                "usage: aseprite_verify <decode-file <path> [max_cel_bytes] | save-confined <root> <candidate>>"
            );
            ExitCode::from(2)
        }
    }
}
