use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use owo_pixel_core::{CanvasSize, ColorMode, Document};
use owo_pixel_io::{
    OPIX_MAGIC_V1, OpixDecodeLimits, OpixMetadata, decode_opix, encode_document, load_opix,
    save_opix_atomic,
};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        eprintln!("usage: opix_verify <decode-file|save-confined|emit-malformed> ...");
        return ExitCode::from(2);
    }

    match args[1].as_str() {
        "decode-file" => {
            if args.len() != 3 {
                eprintln!("usage: opix_verify decode-file <path>");
                return ExitCode::from(2);
            }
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
        "save-confined" => {
            if args.len() != 4 {
                eprintln!("usage: opix_verify save-confined <root> <candidate>");
                return ExitCode::from(2);
            }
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
        "emit-malformed" => {
            if args.len() != 4 {
                eprintln!(
                    "usage: opix_verify emit-malformed <bad-magic|corrupt-digest|zip-bomb> <out>"
                );
                return ExitCode::from(2);
            }
            let kind = args[2].as_str();
            let out = PathBuf::from(&args[3]);
            let bytes = match kind {
                "bad-magic" => {
                    let doc =
                        Document::new(CanvasSize::new(16, 16).expect("16x16"), ColorMode::Rgba32)
                            .expect("doc");
                    let mut b = encode_document(&doc).expect("encode");
                    b[0] = b'Z';
                    let n = b.len() - 32;
                    let d = blake3::hash(&b[..n]);
                    b[n..].copy_from_slice(d.as_bytes());
                    b
                }
                "corrupt-digest" => {
                    let doc =
                        Document::new(CanvasSize::new(16, 16).expect("16x16"), ColorMode::Rgba32)
                            .expect("doc");
                    let mut b = encode_document(&doc).expect("encode");
                    b[10] ^= 0x55;
                    b
                }
                "zip-bomb" => {
                    let cel_w: u16 = 2048;
                    let cel_h: u16 = 2048;
                    let uncompressed_len: u32 = u32::from(cel_w) * u32::from(cel_h) * 4;
                    let zeros = vec![0u8; uncompressed_len as usize];
                    let compressed = lz4_flex::block::compress(&zeros);
                    let compressed_len = compressed.len() as u32;

                    let mut p = Vec::new();
                    p.extend_from_slice(OPIX_MAGIC_V1);
                    p.extend_from_slice(&cel_w.to_le_bytes());
                    p.extend_from_slice(&cel_h.to_le_bytes());
                    p.push(2);
                    p.push(0);
                    p.push(0);
                    p.push(0);
                    p.extend_from_slice(&0u16.to_le_bytes());
                    p.extend_from_slice(&1u16.to_le_bytes());
                    p.extend_from_slice(&5u16.to_le_bytes());
                    p.extend_from_slice(&0u16.to_le_bytes());
                    p.extend_from_slice(&5u32.to_le_bytes());
                    p.extend_from_slice(&5u32.to_le_bytes());
                    p.extend_from_slice(&0u32.to_le_bytes());
                    p.extend_from_slice(&(-1i32).to_le_bytes());
                    p.push(0);
                    p.push(1);
                    p.push(255);
                    p.push(0);
                    p.extend_from_slice(&1u16.to_le_bytes());
                    p.push(b'L');
                    for _ in 0..5 {
                        p.extend_from_slice(&100u32.to_le_bytes());
                    }
                    for _ in 0..5 {
                        p.extend_from_slice(&cel_w.to_le_bytes());
                        p.extend_from_slice(&cel_h.to_le_bytes());
                        p.extend_from_slice(&uncompressed_len.to_le_bytes());
                        p.extend_from_slice(&compressed_len.to_le_bytes());
                        p.extend_from_slice(&compressed);
                    }
                    for frame_idx in 0u16..5 {
                        p.extend_from_slice(&0u16.to_le_bytes());
                        p.extend_from_slice(&frame_idx.to_le_bytes());
                        p.extend_from_slice(&0i32.to_le_bytes());
                        p.extend_from_slice(&0i32.to_le_bytes());
                        p.push(255);
                        p.extend_from_slice(&u32::from(frame_idx).to_le_bytes());
                    }
                    let d = blake3::hash(&p);
                    p.extend_from_slice(d.as_bytes());
                    p
                }
                _ => {
                    eprintln!("unknown malformed kind: {kind}");
                    return ExitCode::from(2);
                }
            };
            if let Err(err) = fs::write(&out, &bytes) {
                eprintln!("WRITE ERROR: {err}");
                return ExitCode::from(1);
            }
            // Confirm locally that decode_opix rejects it.
            assert!(decode_opix(&bytes, &OpixDecodeLimits::default()).is_err());
            println!("EMITTED {} ({} bytes)", out.display(), bytes.len());
            ExitCode::SUCCESS
        }
        other => {
            eprintln!("unknown subcommand: {other}");
            ExitCode::from(2)
        }
    }
}
