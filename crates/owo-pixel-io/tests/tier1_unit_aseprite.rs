use owo_pixel_core::{
    BlendMode, CanvasSize, ColorMode, Document, DocumentLimits, LayerKind, Palette, PixelBuffer,
    PixelValue, Rgba8, TagDirection,
};
use owo_pixel_io::{
    ASEPRITE_FRAME_MAGIC, ASEPRITE_HEADER_MAGIC, AsepriteDecodeLimits, AsepriteWarning, CHUNK_CEL,
    CHUNK_LAYER, CHUNK_PALETTE, CHUNK_SLICE, CHUNK_TAGS, CHUNK_TILESET, CHUNK_USER_DATA, IoError,
    decode_aseprite, encode_aseprite,
};

fn build_chunk(chunk_type: u16, payload: &[u8]) -> Vec<u8> {
    let size = (6 + payload.len()) as u32;
    let mut out = Vec::with_capacity(size as usize);
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&chunk_type.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

fn build_frame(duration_ms: u16, chunks: &[Vec<u8>]) -> Vec<u8> {
    let chunk_bytes: usize = chunks.iter().map(Vec::len).sum();
    let frame_size = (16 + chunk_bytes) as u32;
    let count_u32 = chunks.len() as u32;
    let old_count = u16::try_from(chunks.len()).unwrap_or(0xFFFF);

    let mut out = Vec::with_capacity(frame_size as usize);
    out.extend_from_slice(&frame_size.to_le_bytes());
    out.extend_from_slice(&ASEPRITE_FRAME_MAGIC.to_le_bytes());
    out.extend_from_slice(&old_count.to_le_bytes());
    out.extend_from_slice(&duration_ms.to_le_bytes());
    out.extend_from_slice(&[0u8; 2]);
    out.extend_from_slice(&count_u32.to_le_bytes());
    for c in chunks {
        out.extend_from_slice(c);
    }
    out
}

fn build_aseprite_file(
    width: u16,
    height: u16,
    bpp: u16,
    transparent_index: u8,
    frames: &[Vec<u8>],
) -> Vec<u8> {
    let total_size = (128 + frames.iter().map(Vec::len).sum::<usize>()) as u32;
    let mut out = Vec::with_capacity(total_size as usize);
    out.extend_from_slice(&total_size.to_le_bytes());
    out.extend_from_slice(&ASEPRITE_HEADER_MAGIC.to_le_bytes());
    out.extend_from_slice(&(frames.len() as u16).to_le_bytes());
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&bpp.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes()); // flags: layer opacity valid
    out.extend_from_slice(&100u16.to_le_bytes()); // speed
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.push(transparent_index);
    out.extend_from_slice(&[0u8; 3]);
    out.extend_from_slice(&0u16.to_le_bytes()); // num colors
    out.push(1);
    out.push(1);
    out.extend_from_slice(&0i16.to_le_bytes());
    out.extend_from_slice(&0i16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(&[0u8; 84]);
    assert_eq!(out.len(), 128);
    for f in frames {
        out.extend_from_slice(f);
    }
    out
}

fn layer_chunk_payload(
    flags: u16,
    layer_type: u16,
    child_level: u16,
    blend_mode: u16,
    opacity: u8,
    name: &str,
) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&flags.to_le_bytes());
    p.extend_from_slice(&layer_type.to_le_bytes());
    p.extend_from_slice(&child_level.to_le_bytes());
    p.extend_from_slice(&0u16.to_le_bytes());
    p.extend_from_slice(&0u16.to_le_bytes());
    p.extend_from_slice(&blend_mode.to_le_bytes());
    p.push(opacity);
    p.extend_from_slice(&[0u8; 3]);
    p.extend_from_slice(&(name.len() as u16).to_le_bytes());
    p.extend_from_slice(name.as_bytes());
    p
}

#[test]
fn roundtrip_rgba_layers_groups_blend_modes_cels_linked_and_tags() {
    let size = CanvasSize::new(16, 16).unwrap();
    let mut doc = Document::new(size, ColorMode::Rgba32).unwrap();
    let root_layer = doc.root_layers()[0];
    let f0 = doc.frames()[0].id;
    let f1 = doc.add_frame(150).unwrap();
    let f2 = doc.add_frame(200).unwrap();
    doc.set_frame_duration(0, 75).unwrap();

    // Group with nested image layer (Multiply blend, opacity 180, locked).
    let grp = doc.add_layer("FX Group", LayerKind::Group, None).unwrap();
    doc.set_layer_opacity(grp, 220).unwrap();
    let child = doc.add_layer("Glow", LayerKind::Image, Some(grp)).unwrap();
    doc.set_layer_blend_mode(child, BlendMode::Add).unwrap();
    doc.set_layer_opacity(child, 180).unwrap();
    doc.set_layer_visible(child, false).unwrap();

    doc.set_pixel(
        root_layer,
        f0,
        2,
        3,
        PixelValue::Rgba(Rgba8::new(255, 10, 20, 255)),
    )
    .unwrap();
    doc.set_pixel(
        root_layer,
        f0,
        5,
        6,
        PixelValue::Rgba(Rgba8::new(10, 200, 30, 128)),
    )
    .unwrap();
    // Link frame 1 on root_layer to frame 0 with custom cel opacity.
    doc.link_cel(root_layer, f0, f1).unwrap();
    doc.set_cel_opacity(root_layer, f1, 120).unwrap();

    // Distinct cel on frame 2 and on nested child layer.
    doc.set_pixel(
        root_layer,
        f2,
        10,
        10,
        PixelValue::Rgba(Rgba8::new(0, 128, 255, 255)),
    )
    .unwrap();
    doc.set_pixel(
        child,
        f0,
        1,
        1,
        PixelValue::Rgba(Rgba8::new(255, 255, 0, 255)),
    )
    .unwrap();
    doc.set_layer_locked(child, true).unwrap();

    doc.add_tag("idle", 0, 1, TagDirection::Forward).unwrap();
    doc.add_tag("loop", 0, 2, TagDirection::PingPong).unwrap();

    let bytes = encode_aseprite(&doc).expect("encode aseprite");
    let decoded =
        decode_aseprite(&bytes, &AsepriteDecodeLimits::default()).expect("decode aseprite");
    assert!(
        decoded.warnings.is_empty(),
        "unexpected warnings: {:?}",
        decoded.warnings
    );

    let d = &decoded.document;
    assert_eq!(d.size(), doc.size());
    assert_eq!(d.color_mode(), ColorMode::Rgba32);
    assert_eq!(d.frames().len(), 3);
    assert_eq!(d.frames()[0].duration_ms, 75);
    assert_eq!(d.frames()[1].duration_ms, 150);
    assert_eq!(d.frames()[2].duration_ms, 200);
    assert_eq!(d.tags(), doc.tags());
    assert_eq!(d.layer_count(), doc.layer_count());

    // Verify linked cel sharing preserved across frames 0 and 1.
    let r_lid = d.root_layers()[0];
    let c0 = d.cel(r_lid, d.frames()[0].id).expect("f0 cel");
    let c1 = d.cel(r_lid, d.frames()[1].id).expect("f1 linked cel");
    assert_eq!(c0.data_id, c1.data_id, "linked cel must share CelDataId");
    assert_eq!(c1.opacity, 120);

    // Verify nested group & locked child attributes.
    let d_grp = d.layer(d.root_layers()[1]).unwrap();
    assert_eq!(d_grp.name(), "FX Group");
    assert_eq!(d_grp.kind(), LayerKind::Group);
    assert_eq!(d_grp.opacity(), 220);
    assert_eq!(d_grp.children().len(), 1);
    let d_child = d.layer(d_grp.children()[0]).unwrap();
    assert_eq!(d_child.name(), "Glow");
    assert_eq!(d_child.blend_mode(), BlendMode::Add);
    assert_eq!(d_child.opacity(), 180);
    assert!(!d_child.visible());
    assert!(d_child.locked());

    // Pixel-exact compositing parity across all frames.
    for fi in 0..3 {
        assert_eq!(
            d.composite_frame_hash(fi).unwrap(),
            doc.composite_frame_hash(fi).unwrap(),
            "frame {fi} hash mismatch"
        );
    }
}

#[test]
fn roundtrip_indexed8_clut_palette_and_transparent_index() {
    let size = CanvasSize::new(16, 16).unwrap();
    let mut doc = Document::new(size, ColorMode::Indexed8).unwrap();
    let palette = Palette::new(
        ColorMode::Indexed8,
        vec![
            Rgba8::TRANSPARENT,
            Rgba8::new(0x11, 0x22, 0x33, 0xFF),
            Rgba8::new(0xAA, 0xBB, 0xCC, 0xFF),
            Rgba8::new(0xFF, 0x44, 0x00, 0x80),
        ],
        Some(0),
    )
    .unwrap();
    doc.set_palette(palette.clone()).unwrap();

    let lid = doc.root_layers()[0];
    let fid = doc.frames()[0].id;
    doc.set_pixel(lid, fid, 0, 0, PixelValue::Index(1)).unwrap();
    doc.set_pixel(lid, fid, 15, 15, PixelValue::Index(3))
        .unwrap();

    let bytes = encode_aseprite(&doc).unwrap();
    let decoded = decode_aseprite(&bytes, &AsepriteDecodeLimits::default()).unwrap();
    assert!(decoded.warnings.is_empty());
    assert_eq!(decoded.document.color_mode(), ColorMode::Indexed8);
    assert_eq!(decoded.document.palette().entries(), palette.entries());
    assert_eq!(decoded.document.palette().transparent_index(), Some(0));
    assert_eq!(
        decoded.document.composite_frame_hash(0).unwrap(),
        doc.composite_frame_hash(0).unwrap()
    );
}

#[test]
fn unsupported_post_mvp_chunks_emit_graceful_warnings() {
    let layer = build_chunk(
        CHUNK_LAYER,
        &layer_chunk_payload(0x0003, 0, 0, 0, 255, "Base"),
    );
    let tileset = build_chunk(CHUNK_TILESET, &[0u8; 16]);
    let slice = build_chunk(CHUNK_SLICE, &[0u8; 12]);
    let user_data = build_chunk(CHUNK_USER_DATA, &[0u8; 8]);
    let frame = build_frame(100, &[layer, tileset, slice, user_data]);
    let bytes = build_aseprite_file(16, 16, 32, 0, &[frame]);

    let decoded = decode_aseprite(&bytes, &AsepriteDecodeLimits::default()).unwrap();
    assert_eq!(decoded.warnings.len(), 3);
    assert_eq!(
        decoded.warnings,
        vec![
            AsepriteWarning::UnsupportedChunk {
                frame_index: 0,
                chunk_type: CHUNK_TILESET
            },
            AsepriteWarning::UnsupportedChunk {
                frame_index: 0,
                chunk_type: CHUNK_SLICE
            },
            AsepriteWarning::UnsupportedChunk {
                frame_index: 0,
                chunk_type: CHUNK_USER_DATA
            },
        ]
    );
}

#[test]
fn rejects_zip_bomb_pre_allocation() {
    // Craft a tiny zlib payload that expands to 256*256*4 = 262,144 bytes,
    // while setting max_decompressed_cel_bytes to 4096.
    let big_raw = vec![0xAAu8; 256 * 256 * 4];
    let compressed = miniz_oxide::deflate::compress_to_vec_zlib(&big_raw, 6);
    assert!(compressed.len() < 4096, "bomb payload must be small");

    let layer = build_chunk(
        CHUNK_LAYER,
        &layer_chunk_payload(0x0003, 0, 0, 0, 255, "Bomb"),
    );
    let mut cel_payload = Vec::new();
    cel_payload.extend_from_slice(&0u16.to_le_bytes()); // layer 0
    cel_payload.extend_from_slice(&0i16.to_le_bytes()); // x
    cel_payload.extend_from_slice(&0i16.to_le_bytes()); // y
    cel_payload.push(255); // opacity
    cel_payload.extend_from_slice(&2u16.to_le_bytes()); // compressed image
    cel_payload.extend_from_slice(&0i16.to_le_bytes()); // z-index
    cel_payload.extend_from_slice(&[0u8; 5]); // future
    cel_payload.extend_from_slice(&256u16.to_le_bytes()); // w
    cel_payload.extend_from_slice(&256u16.to_le_bytes()); // h
    cel_payload.extend_from_slice(&compressed);

    let cel = build_chunk(CHUNK_CEL, &cel_payload);
    let frame = build_frame(100, &[layer, cel]);
    let bytes = build_aseprite_file(256, 256, 32, 0, &[frame]);

    let limits = AsepriteDecodeLimits {
        max_decompressed_cel_bytes: 4096,
        ..AsepriteDecodeLimits::default()
    };
    let err = decode_aseprite(&bytes, &limits).expect_err("zip bomb must be rejected");
    assert!(matches!(
        err,
        IoError::LimitExceeded {
            kind: "decompressed_cel_bytes",
            ..
        }
    ));
}

#[test]
fn rejects_cyclic_and_self_linked_cels() {
    let layer = build_chunk(
        CHUNK_LAYER,
        &layer_chunk_payload(0x0003, 0, 0, 0, 255, "L0"),
    );
    let make_linked = |target_frame: u16| {
        let mut p = Vec::new();
        p.extend_from_slice(&0u16.to_le_bytes()); // layer 0
        p.extend_from_slice(&0i16.to_le_bytes());
        p.extend_from_slice(&0i16.to_le_bytes());
        p.push(255);
        p.extend_from_slice(&1u16.to_le_bytes()); // linked
        p.extend_from_slice(&0i16.to_le_bytes());
        p.extend_from_slice(&[0u8; 5]);
        p.extend_from_slice(&target_frame.to_le_bytes());
        build_chunk(CHUNK_CEL, &p)
    };

    // Frame 0 links to Frame 1, Frame 1 links to Frame 0 (2-cycle).
    let f0 = build_frame(100, &[layer.clone(), make_linked(1)]);
    let f1 = build_frame(100, &[make_linked(0)]);
    let cycle_bytes = build_aseprite_file(16, 16, 32, 0, &[f0, f1]);
    let err = decode_aseprite(&cycle_bytes, &AsepriteDecodeLimits::default())
        .expect_err("2-cycle linked cel must fail");
    assert!(matches!(
        err,
        IoError::InvalidFormat {
            context: "cyclic_linked_cel"
        }
    ));

    // Self-link: Frame 0 links to Frame 0.
    let f0_self = build_frame(100, &[layer, make_linked(0)]);
    let self_bytes = build_aseprite_file(16, 16, 32, 0, &[f0_self]);
    let err = decode_aseprite(&self_bytes, &AsepriteDecodeLimits::default())
        .expect_err("self-linked cel must fail");
    assert!(matches!(
        err,
        IoError::InvalidFormat {
            context: "cyclic_linked_cel"
        }
    ));
}

#[test]
fn rejects_oversized_dimensions_frames_layers_and_bad_chunk_sizes() {
    let empty_frame = build_frame(100, &[]);
    // Oversized width (> limits.document.max_width)
    let big_dim = build_aseprite_file(128, 16, 32, 0, &[empty_frame]);
    let tight = AsepriteDecodeLimits {
        document: DocumentLimits::new(64, 64, 8, 4).unwrap(),
        ..AsepriteDecodeLimits::default()
    };
    let err = decode_aseprite(&big_dim, &tight).expect_err("oversized width must fail");
    assert!(matches!(err, IoError::LimitExceeded { .. }));

    // Bad chunk size (< 6)
    let mut bad_chunk = Vec::new();
    bad_chunk.extend_from_slice(&4u32.to_le_bytes()); // invalid size < 6
    bad_chunk.extend_from_slice(&CHUNK_PALETTE.to_le_bytes());
    let f = build_frame(100, &[bad_chunk]);
    let bytes = build_aseprite_file(16, 16, 32, 0, &[f]);
    let err = decode_aseprite(&bytes, &AsepriteDecodeLimits::default())
        .expect_err("chunk size < 6 must fail");
    assert!(matches!(err, IoError::InvalidFormat { .. }));

    // Tags chunk with count exceeding limit
    let mut tags_payload = Vec::new();
    tags_payload.extend_from_slice(&10u16.to_le_bytes()); // 10 tags
    tags_payload.extend_from_slice(&[0u8; 8]);
    let tags_chunk = build_chunk(CHUNK_TAGS, &tags_payload);
    let layer = build_chunk(
        CHUNK_LAYER,
        &layer_chunk_payload(0x0003, 0, 0, 0, 255, "L0"),
    );
    let f_tags = build_frame(100, &[layer, tags_chunk]);
    let tag_bytes = build_aseprite_file(16, 16, 32, 0, &[f_tags]);
    let tag_limits = AsepriteDecodeLimits {
        max_tags: 4,
        ..AsepriteDecodeLimits::default()
    };
    let err = decode_aseprite(&tag_bytes, &tag_limits).expect_err("excessive tag count must fail");
    assert!(matches!(err, IoError::LimitExceeded { kind: "tags", .. }));

    // Verify PixelBuffer import helper works for Indexed4 -> .aseprite -> Indexed8.
    let mut doc4 = Document::new(CanvasSize::new(8, 8).unwrap(), ColorMode::Indexed4).unwrap();
    let lid = doc4.root_layers()[0];
    let fid = doc4.frames()[0].id;
    let mut buf4 = PixelBuffer::new_empty(ColorMode::Indexed4, 4, 4, doc4.palette()).unwrap();
    buf4.set_pixel(1, 1, PixelValue::Index(2)).unwrap();
    doc4.put_cel(lid, fid, 2, 2, buf4).unwrap();
    let ase4 = encode_aseprite(&doc4).unwrap();
    let dec4 = decode_aseprite(&ase4, &AsepriteDecodeLimits::default()).unwrap();
    assert_eq!(dec4.document.color_mode(), ColorMode::Indexed8);
    assert_eq!(
        dec4.document.composite_frame_hash(0).unwrap(),
        doc4.composite_frame_hash(0).unwrap()
    );
}

#[test]
fn grayscale_16bpp_partial_palette_tilemap_and_warning_paths() {
    // 1. 16-bit grayscale cel -> promoted to Rgba32 with warning.
    let layer = build_chunk(
        CHUNK_LAYER,
        &layer_chunk_payload(0x0003, 0, 0, 99, 255, "Gray"), // unknown blend mode 99
    );
    // Tilemap layer (type=2) with 4-byte tileset index at end -> skipped, keeps index alignment!
    let mut tilemap_layer_payload = layer_chunk_payload(0x0003, 2, 0, 0, 255, "Tilemap");
    tilemap_layer_payload.extend_from_slice(&0u32.to_le_bytes());
    let tilemap_layer = build_chunk(CHUNK_LAYER, &tilemap_layer_payload);

    let layer2 = build_chunk(
        CHUNK_LAYER,
        &layer_chunk_payload(0x0003, 0, 0, 0, 255, "Top"),
    );

    // Raw 16bpp 2x1 cel on layer 0 with non-zero z-index (-2)
    let mut cel0 = Vec::new();
    cel0.extend_from_slice(&0u16.to_le_bytes()); // layer 0
    cel0.extend_from_slice(&1i16.to_le_bytes());
    cel0.extend_from_slice(&2i16.to_le_bytes());
    cel0.push(255);
    cel0.extend_from_slice(&0u16.to_le_bytes()); // raw
    cel0.extend_from_slice(&(-2i16).to_le_bytes()); // z-index != 0
    cel0.extend_from_slice(&[0u8; 5]);
    cel0.extend_from_slice(&2u16.to_le_bytes()); // w
    cel0.extend_from_slice(&1u16.to_le_bytes()); // h
    cel0.extend_from_slice(&[0x40, 0xFF, 0xC0, 0x80]); // two grayscale+alpha pixels

    // Compressed tilemap cel (type=3) on layer 1 -> warning & skipped
    let mut cel1 = Vec::new();
    cel1.extend_from_slice(&1u16.to_le_bytes());
    cel1.extend_from_slice(&0i16.to_le_bytes());
    cel1.extend_from_slice(&0i16.to_le_bytes());
    cel1.push(255);
    cel1.extend_from_slice(&3u16.to_le_bytes()); // compressed tilemap
    cel1.extend_from_slice(&0i16.to_le_bytes());
    cel1.extend_from_slice(&[0u8; 5]);
    cel1.extend_from_slice(&[0u8; 8]);

    // Raw 16bpp 1x1 cel on layer 2 (verifying layer index 2 wasn't shifted by skipped layer 1!)
    let mut cel2 = Vec::new();
    cel2.extend_from_slice(&2u16.to_le_bytes());
    cel2.extend_from_slice(&4i16.to_le_bytes());
    cel2.extend_from_slice(&4i16.to_le_bytes());
    cel2.push(255);
    cel2.extend_from_slice(&0u16.to_le_bytes());
    cel2.extend_from_slice(&0i16.to_le_bytes());
    cel2.extend_from_slice(&[0u8; 5]);
    cel2.extend_from_slice(&1u16.to_le_bytes());
    cel2.extend_from_slice(&1u16.to_le_bytes());
    cel2.extend_from_slice(&[0xFF, 0xFF]);

    // Tag with ping-pong-reverse direction (3) -> mapped to PingPong with warning
    let mut tag_p = Vec::new();
    tag_p.extend_from_slice(&1u16.to_le_bytes());
    tag_p.extend_from_slice(&[0u8; 8]);
    tag_p.extend_from_slice(&0u16.to_le_bytes());
    tag_p.extend_from_slice(&0u16.to_le_bytes());
    tag_p.push(3); // ping-pong-reverse
    tag_p.extend_from_slice(&0u16.to_le_bytes());
    tag_p.extend_from_slice(&[0u8; 6]);
    tag_p.extend_from_slice(&[0u8; 3]);
    tag_p.push(0);
    tag_p.extend_from_slice(&3u16.to_le_bytes());
    tag_p.extend_from_slice(b"ppr");

    // Partial palette update with named entry (flags=1)
    let mut pal_p = Vec::new();
    pal_p.extend_from_slice(&4u32.to_le_bytes()); // size 4
    pal_p.extend_from_slice(&1u32.to_le_bytes()); // first 1
    pal_p.extend_from_slice(&2u32.to_le_bytes()); // last 2
    pal_p.extend_from_slice(&[0u8; 8]);
    // Entry 1 (named)
    pal_p.extend_from_slice(&1u16.to_le_bytes());
    pal_p.extend_from_slice(&[10, 20, 30, 255]);
    pal_p.extend_from_slice(&3u16.to_le_bytes());
    pal_p.extend_from_slice(b"red");
    // Entry 2 (unnamed)
    pal_p.extend_from_slice(&0u16.to_le_bytes());
    pal_p.extend_from_slice(&[40, 50, 60, 255]);

    let frame = build_frame(
        0, // duration 0 -> falls back to header speed (100)
        &[
            layer,
            tilemap_layer,
            layer2,
            build_chunk(CHUNK_PALETTE, &pal_p),
            build_chunk(CHUNK_TAGS, &tag_p),
            build_chunk(CHUNK_CEL, &cel0),
            build_chunk(CHUNK_CEL, &cel1),
            build_chunk(CHUNK_CEL, &cel2),
        ],
    );
    let bytes = build_aseprite_file(8, 8, 16, 0, &[frame]);
    let decoded = decode_aseprite(&bytes, &AsepriteDecodeLimits::default()).unwrap();

    assert_eq!(decoded.document.color_mode(), ColorMode::Rgba32);
    assert_eq!(decoded.document.frames()[0].duration_ms, 100);
    assert_eq!(decoded.document.layer_count(), 2);
    assert_eq!(decoded.document.palette().entries().len(), 4);
    assert_eq!(
        decoded.document.palette().entries()[1],
        Rgba8::new(10, 20, 30, 255)
    );
    assert_eq!(decoded.document.tags()[0].direction, TagDirection::PingPong);

    // Verify expected warnings were recorded.
    assert!(
        decoded
            .warnings
            .contains(&AsepriteWarning::GrayscaleConvertedToRgba)
    );
    assert!(
        decoded
            .warnings
            .contains(&AsepriteWarning::UnsupportedBlendMode {
                layer_index: 0,
                blend_mode: 99,
            })
    );
    assert!(
        decoded
            .warnings
            .contains(&AsepriteWarning::UnsupportedLayerType {
                layer_index: 1,
                layer_type: 2,
            })
    );
    assert!(
        decoded
            .warnings
            .contains(&AsepriteWarning::NonZeroCelZIndex {
                frame_index: 0,
                layer_index: 0,
                z_index: -2,
            })
    );
    assert!(
        decoded
            .warnings
            .contains(&AsepriteWarning::UnsupportedCelType {
                frame_index: 0,
                layer_index: 1,
                cel_type: 3,
            })
    );
    assert!(
        decoded
            .warnings
            .contains(&AsepriteWarning::UnsupportedTagDirection {
                tag_name: String::from("ppr"),
                direction: 3,
            })
    );

    // Check pixel on layer 2 (Top) decoded accurately.
    let top_lid = decoded.document.root_layers()[1];
    let fid = decoded.document.frames()[0].id;
    let cel = decoded.document.cel(top_lid, fid).expect("top cel");
    assert_eq!((cel.x, cel.y), (4, 4));
}

#[test]
fn rejects_corrupt_zlib_and_invalid_layer_child_level() {
    // 1. Corrupt zlib payload
    let layer = build_chunk(
        CHUNK_LAYER,
        &layer_chunk_payload(0x0003, 0, 0, 0, 255, "L0"),
    );
    let mut bad_zlib = Vec::new();
    bad_zlib.extend_from_slice(&0u16.to_le_bytes());
    bad_zlib.extend_from_slice(&0i16.to_le_bytes());
    bad_zlib.extend_from_slice(&0i16.to_le_bytes());
    bad_zlib.push(255);
    bad_zlib.extend_from_slice(&2u16.to_le_bytes()); // compressed
    bad_zlib.extend_from_slice(&0i16.to_le_bytes());
    bad_zlib.extend_from_slice(&[0u8; 5]);
    bad_zlib.extend_from_slice(&4u16.to_le_bytes());
    bad_zlib.extend_from_slice(&4u16.to_le_bytes());
    bad_zlib.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]); // invalid zlib stream
    let f = build_frame(100, &[layer, build_chunk(CHUNK_CEL, &bad_zlib)]);
    let bytes = build_aseprite_file(16, 16, 32, 0, &[f]);
    assert!(matches!(
        decode_aseprite(&bytes, &AsepriteDecodeLimits::default()),
        Err(IoError::DecompressionFailed { .. })
    ));

    // 2. Invalid layer child_level (child_level=2 with no parent group)
    let bad_layer = build_chunk(
        CHUNK_LAYER,
        &layer_chunk_payload(0x0003, 0, 2, 0, 255, "Orphan"),
    );
    let f2 = build_frame(100, &[bad_layer]);
    let bytes2 = build_aseprite_file(16, 16, 32, 0, &[f2]);
    assert!(matches!(
        decode_aseprite(&bytes2, &AsepriteDecodeLimits::default()),
        Err(IoError::InvalidFormat {
            context: "invalid_layer_child_level"
        })
    ));
}

#[test]
fn blend_mode_wire_ids_legacy_group_flags_layer_uuids_and_raw_rgba_cel() {
    // 1. Verify Aseprite spec wire IDs: 16 = Addition, 17 = Subtract; 14 (Color) & 15 (Luminosity) warn.
    let l_add = build_chunk(
        CHUNK_LAYER,
        &layer_chunk_payload(0x0003, 0, 0, 16, 255, "AddLayer"),
    );
    let l_sub = build_chunk(
        CHUNK_LAYER,
        &layer_chunk_payload(0x0003, 0, 0, 17, 255, "SubLayer"),
    );
    let l_color = build_chunk(
        CHUNK_LAYER,
        &layer_chunk_payload(0x0003, 0, 0, 14, 255, "ColorLayer"),
    );
    let l_lum = build_chunk(
        CHUNK_LAYER,
        &layer_chunk_payload(0x0003, 0, 0, 15, 255, "LumLayer"),
    );
    // Raw RGBA32 1x1 cel on layer 0
    let mut raw_cel = Vec::new();
    raw_cel.extend_from_slice(&0u16.to_le_bytes());
    raw_cel.extend_from_slice(&3i16.to_le_bytes());
    raw_cel.extend_from_slice(&4i16.to_le_bytes());
    raw_cel.push(255);
    raw_cel.extend_from_slice(&0u16.to_le_bytes()); // raw cel (type 0)
    raw_cel.extend_from_slice(&0i16.to_le_bytes());
    raw_cel.extend_from_slice(&[0u8; 5]);
    raw_cel.extend_from_slice(&1u16.to_le_bytes());
    raw_cel.extend_from_slice(&1u16.to_le_bytes());
    raw_cel.extend_from_slice(&[11, 22, 33, 255]);

    let frame = build_frame(
        100,
        &[
            l_add,
            l_sub,
            l_color,
            l_lum,
            build_chunk(CHUNK_CEL, &raw_cel),
        ],
    );
    let bytes = build_aseprite_file(8, 8, 32, 0, &[frame]);
    let out = decode_aseprite(&bytes, &AsepriteDecodeLimits::default()).unwrap();
    let d = &out.document;
    assert_eq!(
        d.layer(d.root_layers()[0]).unwrap().blend_mode(),
        BlendMode::Add
    );
    assert_eq!(
        d.layer(d.root_layers()[1]).unwrap().blend_mode(),
        BlendMode::Subtract
    );
    assert_eq!(
        d.layer(d.root_layers()[2]).unwrap().blend_mode(),
        BlendMode::Normal
    );
    assert_eq!(
        d.layer(d.root_layers()[3]).unwrap().blend_mode(),
        BlendMode::Normal
    );
    assert!(
        out.warnings
            .contains(&AsepriteWarning::UnsupportedBlendMode {
                layer_index: 2,
                blend_mode: 14,
            })
    );
    assert!(
        out.warnings
            .contains(&AsepriteWarning::UnsupportedBlendMode {
                layer_index: 3,
                blend_mode: 15,
            })
    );

    // 2. Legacy Aseprite (<1.3) group with header_flags=0x0001 (0x0002 unset) and raw_opacity=0
    //    must decode to opacity=255 and BlendMode::Normal (not invisible!).
    let legacy_grp = build_chunk(
        CHUNK_LAYER,
        &layer_chunk_payload(0x0003, 1, 0, 0, 0, "LegacyGroup"),
    );
    let child = build_chunk(
        CHUNK_LAYER,
        &layer_chunk_payload(0x0003, 0, 1, 0, 255, "Child"),
    );
    let f_legacy = build_frame(100, &[legacy_grp, child]);
    let legacy_bytes = build_aseprite_file(8, 8, 32, 0, &[f_legacy]);
    let legacy_out = decode_aseprite(&legacy_bytes, &AsepriteDecodeLimits::default()).unwrap();
    let lg = legacy_out
        .document
        .layer(legacy_out.document.root_layers()[0])
        .unwrap();
    assert_eq!(lg.opacity(), 255);
    assert_eq!(lg.blend_mode(), BlendMode::Normal);

    // 3. Aseprite 1.3.13+ Layer UUID flag (0x0004) appends 16-byte UUID to every 0x2004 chunk.
    let mut uuid_layer_p = layer_chunk_payload(0x0003, 0, 0, 16, 200, "WithUUID");
    uuid_layer_p.extend_from_slice(&[0x55u8; 16]);
    let f_uuid = build_frame(100, &[build_chunk(CHUNK_LAYER, &uuid_layer_p)]);
    let mut uuid_bytes = build_aseprite_file(8, 8, 32, 0, &[f_uuid]);
    // Set header flags = 0x0001 | 0x0002 | 0x0004 = 0x0007 (offset 14..18)
    uuid_bytes[14..18].copy_from_slice(&7u32.to_le_bytes());
    let uuid_out = decode_aseprite(&uuid_bytes, &AsepriteDecodeLimits::default()).unwrap();
    let ul = uuid_out
        .document
        .layer(uuid_out.document.root_layers()[0])
        .unwrap();
    assert_eq!(ul.name(), "WithUUID");
    assert_eq!(ul.blend_mode(), BlendMode::Add);
    assert_eq!(ul.opacity(), 200);
}
