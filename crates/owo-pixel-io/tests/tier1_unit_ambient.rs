use owo_pixel_core::{
    CanvasSize, ColorMode, Document, DocumentLimits, PixelValue, Rgba8, TagDirection,
};
use owo_pixel_io::{
    GIF89A_HEADER, IoError, OWO_MUX_AMBIENT_DEFAULT_FPS, OWO_MUX_AMBIENT_DEFAULT_FRAME_DURATION_MS,
    OWO_MUX_AMBIENT_DEFAULT_HEIGHT, OWO_MUX_AMBIENT_DEFAULT_WIDTH, OWO_MUX_AMBIENT_MAX_HEIGHT,
    OWO_MUX_AMBIENT_MAX_WIDTH, OWO_MUX_AMBIENT_SCHEMA_VERSION, OwoMuxAmbientOptions, PNG_SIGNATURE,
    encode_owo_mux_ambient, export_owo_mux_ambient_atomic, validate_owo_mux_ambient_dimensions,
};

fn build_ambient_doc(width: u16, height: u16, frames: usize, duration_ms: u32) -> Document {
    let mut doc = Document::new_with_limits(
        CanvasSize::new(width, height).expect("valid canvas size"),
        ColorMode::Rgba32,
        DocumentLimits::strict_max(),
    )
    .expect("create doc");
    doc.set_frame_duration(0, duration_ms).expect("set f0 dur");
    for _ in 1..frames {
        doc.add_frame(duration_ms).expect("add frame");
    }
    let layer_id = doc.root_layers()[0];
    for (idx, frame) in doc.frames().to_vec().iter().enumerate() {
        let color = Rgba8::new(
            (32 + (idx * 40) % 200) as u8,
            (80 + (idx * 25) % 150) as u8,
            200,
            255,
        );
        let x = (idx as i32) % i32::from(width);
        let y = (idx as i32) % i32::from(height);
        doc.set_pixel(layer_id, frame.id, x, y, PixelValue::Rgba(color))
            .expect("paint pixel");
    }
    doc
}

fn png_dimensions(bytes: &[u8]) -> (u32, u32) {
    assert!(bytes.len() >= 24);
    assert_eq!(&bytes[0..8], &PNG_SIGNATURE);
    assert_eq!(&bytes[12..16], b"IHDR");
    let w = u32::from_be_bytes(bytes[16..20].try_into().expect("w"));
    let h = u32::from_be_bytes(bytes[20..24].try_into().expect("h"));
    (w, h)
}

#[test]
fn ambient_dimension_validation_enforces_mux_bounds() {
    assert_eq!(OWO_MUX_AMBIENT_SCHEMA_VERSION, 1);
    assert_eq!(OWO_MUX_AMBIENT_DEFAULT_WIDTH, 160);
    assert_eq!(OWO_MUX_AMBIENT_DEFAULT_HEIGHT, 18);
    assert_eq!(OWO_MUX_AMBIENT_MAX_WIDTH, 256);
    assert_eq!(OWO_MUX_AMBIENT_MAX_HEIGHT, 64);
    assert_eq!(OWO_MUX_AMBIENT_DEFAULT_FPS, 24);
    assert_eq!(OWO_MUX_AMBIENT_DEFAULT_FRAME_DURATION_MS, 41);

    for (w, h) in [(1, 1), (160, 18), (256, 64), (8, 8), (256, 1), (1, 64)] {
        assert!(
            validate_owo_mux_ambient_dimensions(w, h).is_ok(),
            "{w}x{h} should be valid"
        );
    }

    for (w, h) in [(0, 18), (160, 0), (0, 0), (257, 18), (160, 65), (300, 100)] {
        let err = validate_owo_mux_ambient_dimensions(w, h).expect_err("must reject");
        assert!(
            matches!(err, IoError::ExportValidation { .. }),
            "expected ExportValidation for {w}x{h}, got {err:?}"
        );
    }
}

#[test]
fn ambient_encode_produces_horizontal_strip_canonical_manifest_and_optional_gif() {
    let mut doc = build_ambient_doc(160, 18, 4, 41);
    doc.add_tag("idle_loop", 0, 3, TagDirection::Forward)
        .expect("add tag");

    let opts = OwoMuxAmbientOptions {
        id: "aurora_wave".into(),
        label: "Aurora Wave".into(),
        fps: 24,
        tag_name: Some("idle_loop".into()),
        loop_animation: true,
        sheet_png_name: "aurora_wave.png".into(),
        include_gif_preview: true,
    };

    let bundle = encode_owo_mux_ambient(&doc, &opts).expect("encode ambient bundle");
    assert_eq!(png_dimensions(&bundle.sheet_png_bytes), (160 * 4, 18));
    assert_eq!(bundle.width, 160);
    assert_eq!(bundle.height, 18);
    assert_eq!(bundle.frame_count, 4);
    assert_eq!(bundle.frame_durations_ms, vec![41, 41, 41, 41]);
    assert_eq!(bundle.fps, 24);

    let gif = bundle
        .gif_preview_bytes
        .as_ref()
        .expect("gif preview requested");
    assert!(gif.starts_with(GIF89A_HEADER));

    let expected_sheet_hash = blake3::hash(&bundle.sheet_png_bytes).to_hex().to_string();
    assert_eq!(bundle.sheet_blake3, expected_sheet_hash);

    // Canonical manifest JSON contains all required keys and values.
    let m = &bundle.manifest_json;
    assert!(m.contains("\"schema_version\": 1"));
    assert!(m.contains("\"id\": \"aurora_wave\""));
    assert!(m.contains("\"label\": \"Aurora Wave\""));
    assert!(m.contains("\"width\": 160"));
    assert!(m.contains("\"height\": 18"));
    assert!(m.contains("\"fps\": 24"));
    assert!(m.contains("\"frame_count\": 4"));
    assert!(m.contains("\"frame_durations_ms\": [\n    41,\n    41,\n    41,\n    41\n  ]"));
    assert!(m.contains("\"loop\": true"));
    assert!(m.contains("\"sheet_png\": \"aurora_wave.png\""));
    assert!(m.contains(&format!("\"blake3\": \"{expected_sheet_hash}\"")));

    // Determinism: encoding twice produces identical bytes & hashes.
    let bundle2 = encode_owo_mux_ambient(&doc, &opts).expect("second encode");
    assert_eq!(bundle.sheet_png_bytes, bundle2.sheet_png_bytes);
    assert_eq!(bundle.manifest_json, bundle2.manifest_json);
    assert_eq!(bundle.gif_preview_bytes, bundle2.gif_preview_bytes);
    assert_eq!(bundle.bundle_blake3, bundle2.bundle_blake3);
}

#[test]
fn ambient_encode_supports_pingpong_tag_and_rejects_invalid_inputs_fail_closed() {
    let mut doc = build_ambient_doc(160, 18, 4, 41);
    doc.add_tag("bounce", 0, 3, TagDirection::PingPong)
        .expect("add pingpong tag");

    let opts = OwoMuxAmbientOptions {
        tag_name: Some("bounce".into()),
        ..OwoMuxAmbientOptions::default()
    };
    let bundle = encode_owo_mux_ambient(&doc, &opts).expect("encode pingpong");
    // PingPong 0..=3 => [0, 1, 2, 3, 2, 1] = 6 frames
    assert_eq!(bundle.frame_count, 6);
    assert_eq!(png_dimensions(&bundle.sheet_png_bytes), (160 * 6, 18));

    // Missing tag fails closed
    let missing = encode_owo_mux_ambient(
        &doc,
        &OwoMuxAmbientOptions {
            tag_name: Some("nonexistent".into()),
            ..OwoMuxAmbientOptions::default()
        },
    );
    assert!(matches!(missing, Err(IoError::ExportValidation { .. })));

    // Oversized width 257x18 fails closed
    let wide_doc = build_ambient_doc(257, 18, 2, 41);
    assert!(matches!(
        encode_owo_mux_ambient(&wide_doc, &OwoMuxAmbientOptions::default()),
        Err(IoError::ExportValidation { .. })
    ));

    // Oversized height 160x65 fails closed
    let tall_doc = build_ambient_doc(160, 65, 2, 41);
    assert!(matches!(
        encode_owo_mux_ambient(&tall_doc, &OwoMuxAmbientOptions::default()),
        Err(IoError::ExportValidation { .. })
    ));

    // Invalid FPS (0 or >60) fails closed
    assert!(matches!(
        encode_owo_mux_ambient(
            &doc,
            &OwoMuxAmbientOptions {
                fps: 0,
                ..OwoMuxAmbientOptions::default()
            }
        ),
        Err(IoError::ExportValidation { .. })
    ));
    assert!(matches!(
        encode_owo_mux_ambient(
            &doc,
            &OwoMuxAmbientOptions {
                fps: 61,
                ..OwoMuxAmbientOptions::default()
            }
        ),
        Err(IoError::ExportValidation { .. })
    ));

    // Invalid id or sheet_png_name traversal fails closed
    assert!(matches!(
        encode_owo_mux_ambient(
            &doc,
            &OwoMuxAmbientOptions {
                id: "../escape".into(),
                ..OwoMuxAmbientOptions::default()
            }
        ),
        Err(IoError::ExportValidation { .. })
    ));
    // Uppercase .PNG accepted; bare ".png" and traversal rejected
    assert!(
        encode_owo_mux_ambient(
            &doc,
            &OwoMuxAmbientOptions {
                sheet_png_name: "aurora.PNG".into(),
                ..OwoMuxAmbientOptions::default()
            }
        )
        .is_ok()
    );
    assert!(matches!(
        encode_owo_mux_ambient(
            &doc,
            &OwoMuxAmbientOptions {
                sheet_png_name: ".png".into(),
                ..OwoMuxAmbientOptions::default()
            }
        ),
        Err(IoError::ExportValidation { .. })
    ));
    assert!(matches!(
        encode_owo_mux_ambient(
            &doc,
            &OwoMuxAmbientOptions {
                sheet_png_name: "../escape.png".into(),
                ..OwoMuxAmbientOptions::default()
            }
        ),
        Err(IoError::ExportValidation { .. })
    ));
}

#[test]
fn ambient_atomic_export_enforces_confinement_with_zero_partial_writes() {
    let doc = build_ambient_doc(160, 18, 3, 41);
    let root = std::env::temp_dir().join(format!("owo-pix16-ambient-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("create test root");

    let manifest = root.join("sliver.json");
    let png = root.join("sliver.png");
    let gif = root.join("sliver.gif");
    let opts = OwoMuxAmbientOptions {
        id: "sliver".into(),
        label: "Sliver".into(),
        sheet_png_name: "sliver.png".into(),
        include_gif_preview: true,
        ..OwoMuxAmbientOptions::default()
    };

    let res = export_owo_mux_ambient_atomic(&manifest, &png, Some(&gif), &doc, &opts, Some(&root))
        .expect("confined export succeeds");
    assert_eq!(res.width, 160);
    assert_eq!(res.height, 18);
    assert_eq!(res.frame_count, 3);
    assert!(manifest.is_file());
    assert!(png.is_file());
    assert!(gif.is_file());

    // Mismatched png_path filename vs options.sheet_png_name fails closed
    let mismatch_err = export_owo_mux_ambient_atomic(
        &root.join("mismatch.json"),
        &root.join("actual.png"),
        None,
        &doc,
        &OwoMuxAmbientOptions {
            sheet_png_name: "other.png".into(),
            ..OwoMuxAmbientOptions::default()
        },
        Some(&root),
    )
    .expect_err("mismatched sheet_png_name must fail");
    assert!(matches!(mismatch_err, IoError::ExportValidation { .. }));
    assert!(!root.join("mismatch.json").exists());

    // Path traversal on png_path leaves zero partial writes (neither manifest nor png written).
    let bad_manifest = root.join("bad.json");
    let bad_png = root.join("../escape.png");
    let err = export_owo_mux_ambient_atomic(
        &bad_manifest,
        &bad_png,
        None,
        &doc,
        &OwoMuxAmbientOptions {
            sheet_png_name: "escape.png".into(),
            ..OwoMuxAmbientOptions::default()
        },
        Some(&root),
    )
    .expect_err("traversal must fail");
    assert!(matches!(err, IoError::PathRejected { .. }));
    assert!(!bad_manifest.exists(), "must leave zero partial writes");

    let _ = std::fs::remove_dir_all(&root);
}
