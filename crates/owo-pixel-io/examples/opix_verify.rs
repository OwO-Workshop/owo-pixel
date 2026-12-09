use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

use owo_pixel_core::{CanvasSize, ColorMode, Document};
use owo_pixel_io::{OpixDecodeLimits, OpixMetadata, load_opix, save_opix_atomic};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("decode-file") if args.len() == 3 => {
            let path = PathBuf::from(&args[2]);
            match load_opix(&path, &OpixDecodeLimits::default(), None) {
                Ok(proj) => {
                    println!(
                        "OK {}x{} layers={} frames={}",
                        proj.document.size().width(),
                        proj.document.size().height(),
                        proj.document.layer_count(),
                        proj.document.frames().len()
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
            match save_opix_atomic(&candidate, &doc, &OpixMetadata::new(), Some(&root)) {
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
            eprintln!("usage: opix_verify <decode-file <path> | save-confined <root> <candidate>>");
            ExitCode::from(2)
        }
    }
}
