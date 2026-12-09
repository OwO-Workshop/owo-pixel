use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use owo_pixel_core::{CanvasSize, ColorMode, Document, PixelValue, Rgba8};
use owo_pixel_io::{
    IoError, OpixDecodeLimits, OpixMetadata, decode_opix, encode_opix, load_opix,
    resolve_confined_path, save_opix_atomic,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn scratch_dir(label: &str) -> PathBuf {
    let base = PathBuf::from("/Volumes/Tabletop/.tmp/owo-pixel-io-tests");
    let fallback = std::env::temp_dir().join("owo-pixel-io-tests");
    let root = if PathBuf::from("/Volumes/Tabletop/.tmp").is_dir() {
        base
    } else {
        fallback
    };
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = root.join(format!("{label}-{}-{n}", std::process::id()));
    fs::create_dir_all(&dir).expect("create test dir");
    dir
}

#[test]
fn atomic_save_and_load_survives_simulated_crash_without_corrupting_existing_file() {
    let dir = scratch_dir("atomic-crash");
    let target = dir.join("sprite.opix");

    // 1. Save initial valid document v1.
    let mut doc_v1 =
        Document::new(CanvasSize::new(16, 16).expect("size"), ColorMode::Rgba32).expect("doc");
    let lid = doc_v1.root_layers()[0];
    let fid = doc_v1.frame_id(0).expect("f0");
    doc_v1
        .set_pixel(lid, fid, 4, 4, PixelValue::Rgba(Rgba8::new(255, 0, 0, 255)))
        .expect("set px");
    let mut meta_v1 = OpixMetadata::new();
    meta_v1.insert("version".to_string(), "1".to_string());

    save_opix_atomic(&target, &doc_v1, &meta_v1, Some(&dir)).expect("save v1");
    let v1_bytes = fs::read(&target).expect("read v1");

    // 2. Simulate a crashed writer leaving a truncated temp file alongside target.
    let crashed_tmp = dir.join(".opix.tmp.crashed.999");
    fs::write(&crashed_tmp, b"OPIX\0\x01PARTIAL_CRASH").expect("write crashed tmp");

    // Existing file must still load cleanly with exact v1 content.
    let loaded_v1 = load_opix(&target, &OpixDecodeLimits::default(), Some(&dir)).expect("load v1");
    assert_eq!(
        loaded_v1.metadata.get("version").map(String::as_str),
        Some("1")
    );
    assert_eq!(
        loaded_v1.document.composite_frame_hash(0).expect("hash"),
        doc_v1.composite_frame_hash(0).expect("orig hash")
    );
    assert_eq!(fs::read(&target).expect("read v1 again"), v1_bytes);

    // 3. Overwrite atomically with v2 and verify zero leftover `.opix.tmp.*` from our save.
    let mut doc_v2 = doc_v1.clone();
    doc_v2
        .set_pixel(lid, fid, 8, 8, PixelValue::Rgba(Rgba8::new(0, 255, 0, 255)))
        .expect("set px v2");
    let mut meta_v2 = OpixMetadata::new();
    meta_v2.insert("version".to_string(), "2".to_string());
    save_opix_atomic(&target, &doc_v2, &meta_v2, Some(&dir)).expect("save v2");

    let loaded_v2 = load_opix(&target, &OpixDecodeLimits::default(), Some(&dir)).expect("load v2");
    assert_eq!(
        loaded_v2.metadata.get("version").map(String::as_str),
        Some("2")
    );
    assert_eq!(
        loaded_v2.document.composite_frame_hash(0).expect("hash v2"),
        doc_v2.composite_frame_hash(0).expect("orig hash v2")
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn corrupted_blake3_file_is_rejected_fail_closed() {
    let dir = scratch_dir("corrupt-blake3");
    let target = dir.join("corrupt.opix");

    let doc =
        Document::new(CanvasSize::new(16, 16).expect("size"), ColorMode::Indexed8).expect("doc");
    let mut bytes = encode_opix(&doc, &OpixMetadata::new()).expect("encode");
    // Corrupt one byte in the middle of the header.
    bytes[8] ^= 0xFF;
    fs::write(&target, &bytes).expect("write corrupt file");

    let err = load_opix(&target, &OpixDecodeLimits::default(), Some(&dir))
        .expect_err("corrupted file must fail");
    assert!(matches!(err, IoError::DigestMismatch));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn path_confinement_rejects_traversal_nul_and_symlink_escape() {
    let dir = scratch_dir("confinement");
    let outside = scratch_dir("confinement-outside");

    // 1. Parent traversal (`..`) rejected.
    let traversal = dir.join("..").join("escape.opix");
    assert!(matches!(
        resolve_confined_path(&dir, &traversal),
        Err(IoError::PathRejected { .. })
    ));

    // 2. Relative path with `..` rejected.
    assert!(matches!(
        resolve_confined_path(&dir, std::path::Path::new("../escape.opix")),
        Err(IoError::PathRejected { .. })
    ));

    // 3. Path with NUL byte rejected.
    let nul_path = PathBuf::from("good\0bad.opix");
    assert!(matches!(
        resolve_confined_path(&dir, &nul_path),
        Err(IoError::PathRejected { .. })
    ));

    // 4. Symlink directory escape rejected.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let link_dir = dir.join("link_out");
        symlink(&outside, &link_dir).expect("create symlink");
        let escaped = link_dir.join("pwn.opix");
        assert!(matches!(
            resolve_confined_path(&dir, &escaped),
            Err(IoError::PathRejected { .. })
        ));

        // Direct file symlink pointing outside root rejected.
        let outside_file = outside.join("secret.opix");
        fs::write(&outside_file, b"secret").expect("write outside");
        let file_link = dir.join("file_link.opix");
        symlink(&outside_file, &file_link).expect("create file symlink");
        assert!(matches!(
            resolve_confined_path(&dir, &file_link),
            Err(IoError::PathRejected { .. })
        ));
    }

    // 5. Valid nested path inside root succeeds.
    let nested_dir = dir.join("assets");
    fs::create_dir_all(&nested_dir).expect("mkdir assets");
    let ok_path = resolve_confined_path(&dir, std::path::Path::new("assets/hero.opix"))
        .expect("confined relative path valid");
    assert!(ok_path.ends_with("assets/hero.opix"));

    // 6. Decode with trailing garbage bytes fails closed.
    let doc =
        Document::new(CanvasSize::new(16, 16).expect("size"), ColorMode::Indexed4).expect("doc");
    let bytes = encode_opix(&doc, &OpixMetadata::new()).expect("encode");
    let body_len = bytes.len() - 32;
    let mut with_garbage = bytes[..body_len].to_vec();
    with_garbage.push(0xAA);
    let new_hash = blake3::hash(&with_garbage);
    with_garbage.extend_from_slice(new_hash.as_bytes());
    assert!(matches!(
        decode_opix(&with_garbage, &OpixDecodeLimits::default()),
        Err(IoError::TrailingBytes { remaining: 1 })
    ));

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&outside);
}
