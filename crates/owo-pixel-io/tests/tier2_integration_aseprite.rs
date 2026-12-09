use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use owo_pixel_core::{
    BlendMode, CanvasSize, ColorMode, Document, LayerKind, Palette, PixelValue, Rgba8, TagDirection,
};
use owo_pixel_io::{
    AsepriteDecodeLimits, IoError, OpixDecodeLimits, OpixMetadata, decode_aseprite, decode_opix,
    encode_aseprite, encode_opix, load_aseprite, save_aseprite_atomic,
};

static DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new(label: &str) -> Self {
        let tabletop_tmp = Path::new("/Volumes/Tabletop/.tmp");
        let base = if tabletop_tmp.is_dir() {
            tabletop_tmp.join("owo-pixel-test-aseprite")
        } else {
            std::env::temp_dir().join("owo-pixel-test-aseprite")
        };
        let pid = std::process::id();
        let seq = DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("{label}-{pid}-{seq}"));
        fs::create_dir_all(&dir).expect("create scratch dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn roundtrip_aseprite_to_opix_to_aseprite_preserves_layers_linked_cels_tags_and_clut() {
    let size = CanvasSize::new(32, 32).unwrap();
    let mut orig = Document::new(size, ColorMode::Indexed8).unwrap();
    let clut = Palette::new(
        ColorMode::Indexed8,
        vec![
            Rgba8::TRANSPARENT,
            Rgba8::new(20, 40, 60, 255),
            Rgba8::new(220, 120, 40, 255),
            Rgba8::new(255, 255, 255, 255),
            Rgba8::new(80, 200, 140, 180),
        ],
        Some(0),
    )
    .unwrap();
    orig.set_palette(clut.clone()).unwrap();

    let bg = orig.root_layers()[0];
    let grp = orig.add_layer("Character", LayerKind::Group, None).unwrap();
    let body = orig.add_layer("Body", LayerKind::Image, Some(grp)).unwrap();
    let fx = orig
        .add_layer("Spark", LayerKind::Image, Some(grp))
        .unwrap();
    orig.set_layer_blend_mode(fx, BlendMode::Screen).unwrap();
    orig.set_layer_opacity(fx, 190).unwrap();

    let f0 = orig.frames()[0].id;
    orig.set_frame_duration(0, 80).unwrap();
    let f1 = orig.add_frame(120).unwrap();
    let f2 = orig.add_frame(160).unwrap();

    orig.set_pixel(bg, f0, 0, 0, PixelValue::Index(1)).unwrap();
    orig.set_pixel(bg, f0, 31, 31, PixelValue::Index(1))
        .unwrap();
    orig.link_cel(bg, f0, f1).unwrap();
    orig.link_cel(bg, f0, f2).unwrap();

    orig.set_pixel(body, f0, 10, 10, PixelValue::Index(2))
        .unwrap();
    orig.set_pixel(body, f1, 11, 10, PixelValue::Index(2))
        .unwrap();
    orig.set_pixel(body, f2, 12, 10, PixelValue::Index(3))
        .unwrap();

    orig.set_pixel(fx, f0, 15, 15, PixelValue::Index(4))
        .unwrap();
    orig.link_cel(fx, f0, f2).unwrap();
    orig.set_cel_opacity(fx, f2, 100).unwrap();
    orig.set_layer_locked(bg, true).unwrap();

    orig.add_tag("walk", 0, 2, TagDirection::Forward).unwrap();
    orig.add_tag("bounce", 1, 2, TagDirection::PingPong)
        .unwrap();

    // Step 1: Document -> .aseprite -> Document
    let ase_bytes_1 = encode_aseprite(&orig).expect("encode aseprite 1");
    let ase_dec_1 =
        decode_aseprite(&ase_bytes_1, &AsepriteDecodeLimits::default()).expect("decode aseprite 1");
    assert!(ase_dec_1.warnings.is_empty());

    // Step 2: Document -> .opix -> Document
    let opix_bytes = encode_opix(&ase_dec_1.document, &OpixMetadata::new()).expect("encode opix");
    let opix_proj = decode_opix(&opix_bytes, &OpixDecodeLimits::default()).expect("decode opix");

    // Step 3: Document -> .aseprite -> Document
    let ase_bytes_2 = encode_aseprite(&opix_proj.document).expect("encode aseprite 2");
    assert_eq!(
        ase_bytes_1, ase_bytes_2,
        ".aseprite -> .opix -> .aseprite must produce bit-identical .aseprite bytes"
    );

    let final_doc = decode_aseprite(&ase_bytes_2, &AsepriteDecodeLimits::default())
        .expect("decode aseprite 2")
        .document;

    assert_eq!(final_doc.color_mode(), ColorMode::Indexed8);
    assert_eq!(final_doc.palette().entries(), clut.entries());
    assert_eq!(final_doc.palette().transparent_index(), Some(0));
    assert_eq!(final_doc.tags(), orig.tags());
    assert_eq!(final_doc.layer_count(), orig.layer_count());
    assert_eq!(final_doc.frames().len(), 3);
    assert_eq!(final_doc.frames()[0].duration_ms, 80);
    assert_eq!(final_doc.frames()[1].duration_ms, 120);
    assert_eq!(final_doc.frames()[2].duration_ms, 160);

    // Verify linked cels survived .aseprite -> .opix -> .aseprite!
    let final_bg = final_doc.root_layers()[0];
    assert!(final_doc.layer(final_bg).unwrap().locked());
    let bg_c0 = final_doc.cel(final_bg, final_doc.frames()[0].id).unwrap();
    let bg_c1 = final_doc.cel(final_bg, final_doc.frames()[1].id).unwrap();
    let bg_c2 = final_doc.cel(final_bg, final_doc.frames()[2].id).unwrap();
    assert_eq!(bg_c0.data_id, bg_c1.data_id);
    assert_eq!(bg_c0.data_id, bg_c2.data_id);

    for fi in 0..3 {
        assert_eq!(
            final_doc.composite_frame_hash(fi).unwrap(),
            orig.composite_frame_hash(fi).unwrap()
        );
    }
}

#[test]
fn confined_atomic_disk_save_and_load_reject_traversal_nul_and_symlinks() {
    let root_guard = ScratchDir::new("confined");
    let root = root_guard.path();
    let subdir = root.join("sprites");
    fs::create_dir_all(&subdir).unwrap();

    let mut doc = Document::new(CanvasSize::new(16, 16).unwrap(), ColorMode::Rgba32).unwrap();
    let lid = doc.root_layers()[0];
    let fid = doc.frames()[0].id;
    doc.set_pixel(lid, fid, 3, 4, PixelValue::Rgba(Rgba8::new(1, 2, 3, 255)))
        .unwrap();

    let target = subdir.join("hero.aseprite");
    save_aseprite_atomic(&target, &doc, Some(root)).expect("confined save");
    let loaded = load_aseprite(&target, &AsepriteDecodeLimits::default(), Some(root))
        .expect("confined load");
    assert_eq!(
        loaded.document.composite_frame_hash(0).unwrap(),
        doc.composite_frame_hash(0).unwrap()
    );

    // Reject parent traversal `..`
    let traversal = root.join("sprites/../escape.aseprite");
    assert!(matches!(
        save_aseprite_atomic(&traversal, &doc, Some(root)),
        Err(IoError::PathRejected { .. })
    ));
    assert!(matches!(
        load_aseprite(&traversal, &AsepriteDecodeLimits::default(), Some(root)),
        Err(IoError::PathRejected { .. })
    ));

    // Reject NUL byte in path
    let nul_path = Path::new("bad\0name.aseprite");
    assert!(matches!(
        save_aseprite_atomic(nul_path, &doc, Some(root)),
        Err(IoError::PathRejected {
            reason: "nul_byte_in_path"
        })
    ));

    // Reject symlink target and symlink directory escape on Unix
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let outside = ScratchDir::new("outside");
        let outside_file = outside.path().join("secret.aseprite");
        save_aseprite_atomic(&outside_file, &doc, None).unwrap();

        let link_file = root.join("link.aseprite");
        symlink(&outside_file, &link_file).unwrap();
        assert!(matches!(
            load_aseprite(&link_file, &AsepriteDecodeLimits::default(), Some(root)),
            Err(IoError::PathRejected { .. })
        ));
        assert!(matches!(
            save_aseprite_atomic(&link_file, &doc, Some(root)),
            Err(IoError::PathRejected { .. })
        ));
    }

    // Reject oversized file before reading into memory
    let tiny_limit = AsepriteDecodeLimits {
        max_file_bytes: 64,
        ..AsepriteDecodeLimits::default()
    };
    assert!(matches!(
        load_aseprite(&target, &tiny_limit, Some(root)),
        Err(IoError::LimitExceeded {
            kind: "file_bytes",
            ..
        })
    ));
}
