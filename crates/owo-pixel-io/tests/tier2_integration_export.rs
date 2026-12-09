use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use owo_pixel_core::{CanvasSize, ColorMode, Document, Palette, PixelValue, Rgba8, TagDirection};
use owo_pixel_io::{
    AsepriteJsonOptions, ClutExportOptions, GIF89A_HEADER, GifExportOptions, IoError,
    OWO_ENGINE_LUT_BYTES, OwoBuddyOptions, PNG_SIGNATURE, SpriteSheetLayout,
    export_aseprite_spritesheet_atomic, export_gif_atomic, export_owo_buddy_atomic,
    export_owo_engine_clut_atomic, export_png_atomic,
};

static DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

fn scratch_dir(label: &str) -> PathBuf {
    let base = if Path::new("/Volumes/Tabletop/.tmp").is_dir() {
        PathBuf::from("/Volumes/Tabletop/.tmp/owo-pixel-test-export")
    } else {
        std::env::temp_dir().join("owo-pixel-test-export")
    };
    let seq = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = base.join(format!("{label}-{}-{seq}", std::process::id()));
    fs::create_dir_all(&dir).expect("create test scratch dir");
    dir
}

struct DirGuard(PathBuf);
impl Drop for DirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build_clut_doc(dim: u16, mode: ColorMode) -> Document {
    let mut doc = Document::new(CanvasSize::new(dim, dim).expect("dim"), mode).expect("doc");
    doc.set_wrap(true, true);
    let mut entries = vec![Rgba8::TRANSPARENT; if mode == ColorMode::Indexed4 { 16 } else { 256 }];
    for (i, slot) in entries.iter_mut().enumerate().skip(1) {
        *slot = Rgba8::new(
            (i as u8).wrapping_mul(17),
            (i as u8).wrapping_mul(31),
            180,
            255,
        );
    }
    doc.set_palette(Palette::new(mode, entries, Some(0)).expect("pal"))
        .expect("set pal");
    let layer = doc.root_layers()[0];
    let f0 = doc.frame_id(0).expect("f0");
    doc.set_pixel(layer, f0, 0, 0, PixelValue::Index(1))
        .expect("p1");
    doc.set_pixel(
        layer,
        f0,
        i32::from(dim - 1),
        i32::from(dim - 1),
        PixelValue::Index(7),
    )
    .expect("p2");
    doc
}

fn build_buddy_doc() -> Document {
    let mut doc =
        Document::new(CanvasSize::new(16, 16).expect("16x16"), ColorMode::Indexed4).expect("doc");
    doc.set_palette(
        Palette::new(
            ColorMode::Indexed4,
            vec![
                Rgba8::TRANSPARENT,
                Rgba8::new(0x8D, 0xB4, 0xFF, 255),
                Rgba8::WHITE,
            ],
            Some(0),
        )
        .expect("pal"),
    )
    .expect("set pal");
    let layer = doc.root_layers()[0];
    let f0 = doc.frame_id(0).expect("f0");
    doc.set_pixel(layer, f0, 3, 3, PixelValue::Index(1))
        .expect("p0");
    doc.set_pixel(layer, f0, 6, 6, PixelValue::Index(2))
        .expect("p1");
    for i in 1..32 {
        let fid = doc.add_frame(125).expect("frame");
        doc.set_pixel(layer, fid, i % 16, 4, PixelValue::Index(1))
            .expect("px");
    }
    doc.add_tag("typing", 0, 7, TagDirection::Forward)
        .expect("t0");
    doc.add_tag("idle", 8, 15, TagDirection::Forward)
        .expect("t1");
    doc.add_tag("thinking", 16, 23, TagDirection::Forward)
        .expect("t2");
    doc.add_tag("alarmed", 24, 31, TagDirection::Forward)
        .expect("t3");
    doc
}

#[test]
fn confined_atomic_exports_all_formats_end_to_end() {
    let root = scratch_dir("all-formats");
    let _guard = DirGuard(root.clone());

    // 1. OwO Engine 64x64 4-bit CLUT & 128x128 8-bit CLUT
    for (dim, mode, stem) in [
        (64u16, ColorMode::Indexed4, "canyon64"),
        (128u16, ColorMode::Indexed8, "dunes128"),
    ] {
        let doc = build_clut_doc(dim, mode);
        let png = PathBuf::from(format!("{stem}.png"));
        let json = PathBuf::from(format!("{stem}.clut.json"));
        let lut = PathBuf::from(format!("{stem}.lut"));
        let out = export_owo_engine_clut_atomic(
            &png,
            &json,
            &lut,
            &doc,
            &ClutExportOptions {
                frame_index: 0,
                texture_filename: format!("{stem}.png"),
                require_toroidal_wrap: true,
            },
            Some(&root),
        )
        .expect("export clut");

        let disk_png = fs::read(root.join(&png)).expect("read png");
        let disk_json = fs::read_to_string(root.join(&json)).expect("read json");
        let disk_lut = fs::read(root.join(&lut)).expect("read lut");
        assert_eq!(&disk_png[0..8], &PNG_SIGNATURE);
        assert_eq!(disk_png, out.texture_png);
        assert_eq!(disk_json, out.metadata_json);
        assert_eq!(disk_lut.len(), OWO_ENGINE_LUT_BYTES);
    }

    // 2. OwO Buddy 16x16 @4x strip PNG + owo-buddies.json
    let buddy = build_buddy_doc();
    let val = export_owo_buddy_atomic(
        Path::new("owo-buddy.png"),
        Path::new("owo-buddies.json"),
        &buddy,
        &OwoBuddyOptions {
            slug: String::from("owo_bot"),
            label: String::from("Owo"),
            color_token: String::from("brand.starlight"),
            strip_path: String::from("owo-buddy.png"),
            upscale_factor: 4,
        },
        Some(&root),
    )
    .expect("export buddy");
    assert_eq!(val.signature_hex, "#8DB4FF");
    let buddy_png = fs::read(root.join("owo-buddy.png")).expect("buddy png");
    assert_eq!(&buddy_png[0..8], &PNG_SIGNATURE);
    // IHDR width = 512 (8 * 64), height = 256 (4 * 64)
    let w = u32::from_be_bytes(buddy_png[16..20].try_into().expect("w"));
    let h = u32::from_be_bytes(buddy_png[20..24].try_into().expect("h"));
    assert_eq!((w, h), (512, 256));

    // 3. Aseprite sprite sheet + GIF89a + single-frame PNG
    let ase_geom = export_aseprite_spritesheet_atomic(
        Path::new("sheet.png"),
        Path::new("sheet.json"),
        &buddy,
        &AsepriteJsonOptions {
            image_name: String::from("sheet.png"),
            sheet_name: String::from("owo_bot"),
            layout: SpriteSheetLayout::Grid { columns: 8 },
            slices: Vec::new(),
        },
        Some(&root),
    )
    .expect("export aseprite");
    assert_eq!((ase_geom.sheet_width, ase_geom.sheet_height), (128, 64));

    export_gif_atomic(
        Path::new("anim.gif"),
        &buddy,
        &GifExportOptions::default(),
        Some(&root),
    )
    .expect("export gif");
    let gif_bytes = fs::read(root.join("anim.gif")).expect("read gif");
    assert_eq!(&gif_bytes[0..6], GIF89A_HEADER);

    export_png_atomic(Path::new("frame0.png"), &buddy, 0, Some(&root)).expect("export png");
    assert!(root.join("frame0.png").is_file());
}

#[test]
fn confined_exports_fail_closed_on_traversal_nul_and_symlink_escape() {
    let root = scratch_dir("confinement");
    let outside = scratch_dir("outside");
    let _g1 = DirGuard(root.clone());
    let _g2 = DirGuard(outside.clone());

    let doc = build_clut_doc(64, ColorMode::Indexed4);

    // Parent directory traversal (`..`)
    let err = export_png_atomic(Path::new("../escape.png"), &doc, 0, Some(&root))
        .expect_err("must reject ..");
    assert!(matches!(err, IoError::PathRejected { .. }));
    assert!(!outside.join("escape.png").exists());

    // Multi-file atomic batch rejects 2nd escaping path without writing 1st valid file.
    let err = export_owo_engine_clut_atomic(
        Path::new("no_partial.png"),
        Path::new("../escape.clut.json"),
        Path::new("no_partial.lut"),
        &doc,
        &ClutExportOptions::default(),
        Some(&root),
    )
    .expect_err("must reject escaping 2nd path");
    assert!(matches!(err, IoError::PathRejected { .. }));
    assert!(
        !root.join("no_partial.png").exists(),
        "batch export must not leave partial 1st file on disk"
    );

    // Multi-file atomic batch rejects duplicate target paths without writing anything.
    let err = export_owo_engine_clut_atomic(
        Path::new("dup.png"),
        Path::new("dup.png"),
        Path::new("dup.lut"),
        &doc,
        &ClutExportOptions::default(),
        Some(&root),
    )
    .expect_err("must reject duplicate target path");
    assert!(matches!(
        err,
        IoError::PathRejected {
            reason: "duplicate_export_target_path"
        }
    ));
    assert!(!root.join("dup.png").exists());

    // Absolute outside-root path
    let err = export_gif_atomic(
        &outside.join("escape.gif"),
        &doc,
        &GifExportOptions::default(),
        Some(&root),
    )
    .expect_err("must reject outside root");
    assert!(matches!(err, IoError::PathRejected { .. }));
    assert!(!outside.join("escape.gif").exists());

    // NUL byte in path
    #[cfg(unix)]
    {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let nul_path = Path::new(OsStr::from_bytes(b"bad\0name.png"));
        let err = export_png_atomic(nul_path, &doc, 0, Some(&root)).expect_err("must reject NUL");
        assert!(matches!(
            err,
            IoError::PathRejected {
                reason: "nul_byte_in_path"
            }
        ));

        // Symlink escape inside confined root
        let link_dir = root.join("link_out");
        std::os::unix::fs::symlink(&outside, &link_dir).expect("create symlink");
        let err = export_owo_engine_clut_atomic(
            Path::new("link_out/pwn.png"),
            Path::new("link_out/pwn.json"),
            Path::new("link_out/pwn.lut"),
            &doc,
            &ClutExportOptions::default(),
            Some(&root),
        )
        .expect_err("must reject symlink escape");
        assert!(matches!(
            err,
            IoError::PathRejected {
                reason: "symlink_not_allowed"
            }
        ));
        assert!(!outside.join("pwn.png").exists());
    }
}
