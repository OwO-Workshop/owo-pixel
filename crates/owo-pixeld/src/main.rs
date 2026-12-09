//! Local Zone B1 zero-network host daemon (`libexec/owo-pixeld`) for OwO Pixel.

use std::process::ExitCode;

use owo_pixel_core::CanvasSize;
use owo_pixel_io::OPIX_FORMAT_VERSION;
use owo_pixel_procgen::wrap_point;

fn usage() {
    println!(
        "owo-pixeld {} (opix v{})\nUsage: owo-pixeld [--version | --help]",
        env!("CARGO_PKG_VERSION"),
        OPIX_FORMAT_VERSION
    );
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("--version") | Some("-V") => {
            println!("owo-pixeld {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("--help") | Some("-h") | None => {
            // Smoke-bind core & procgen symbols until PIX-10 wires the AF_UNIX daemon loop.
            if let Ok(default_size) = CanvasSize::new(64, 64) {
                let _ = wrap_point(0, 0, default_size);
            }
            usage();
            ExitCode::SUCCESS
        }
        Some(flag) => {
            eprintln!("owo-pixeld: unknown argument: {flag}");
            ExitCode::from(2)
        }
    }
}
