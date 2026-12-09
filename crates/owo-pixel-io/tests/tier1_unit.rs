use owo_pixel_core::{
    BlendMode, CanvasSize, ColorMode, Document, DocumentLimits, LayerKind, Palette, PixelBuffer,
    PixelValue, Rgba8, Rgba32Buffer, TagDirection,
};
use owo_pixel_io::{
    IoError, OPIX_MAGIC_V1, OpixDecodeLimits, OpixMetadata, decode_opix, encode_document,
    encode_opix,
};

fn build_rich_document(mode: ColorMode) -> (Document, OpixMetadata) {
    let mut doc = Document::new_with_limits(
        CanvasSize::new(32, 24).expect("valid canvas"),
        mode,
        DocumentLimits::strict_max(),
    )
    .expect("create doc");
    doc.set_wrap(true, false);

    match mode {
        ColorMode::Indexed4 => {
            let mut entries = vec![Rgba8::TRANSPARENT; 6];
            entries[1] = Rgba8::new(255, 64, 32, 255);
            entries[2] = Rgba8::new(32, 192, 255, 255);
            entries[3] = Rgba8::new(255, 255, 255, 255);
            entries[4] = Rgba8::new(20, 20, 20, 200);
            entries[5] = Rgba8::new(128, 255, 0, 255);
            let pal = Palette::new(mode, entries, Some(0)).expect("valid indexed4 palette");
            doc.set_palette(pal).expect("set palette");
        }
        ColorMode::Indexed8 => {
            let mut entries = vec![Rgba8::TRANSPARENT; 32];
            entries[1] = Rgba8::new(10, 20, 30, 255);
            entries[17] = Rgba8::new(240, 180, 90, 255);
            entries[31] = Rgba8::new(90, 220, 140, 180);
            let pal = Palette::new(mode, entries, Some(0)).expect("valid indexed8 palette");
            doc.set_palette(pal).expect("set palette");
        }
        ColorMode::Rgba32 => {
            let pal = Palette::new(
                mode,
                vec![Rgba8::new(255, 0, 0, 255), Rgba8::new(0, 255, 0, 255)],
                None,
            )
            .expect("valid rgba palette");
            doc.set_palette(pal).expect("set palette");
        }
    }

    let base_layer = doc.root_layers()[0];
    doc.set_layer_opacity(base_layer, 230).expect("opacity");
    doc.set_layer_blend_mode(base_layer, BlendMode::Multiply)
        .expect("blend");

    let grp = doc
        .add_layer("FX Group", LayerKind::Group, None)
        .expect("add group");
    doc.set_layer_opacity(grp, 200).expect("group opacity");
    doc.set_layer_blend_mode(grp, BlendMode::Overlay)
        .expect("group blend");

    let child_a = doc
        .add_layer("Highlights", LayerKind::Image, Some(grp))
        .expect("add child_a");
    doc.set_layer_blend_mode(child_a, BlendMode::Add)
        .expect("child_a blend");

    let child_b = doc
        .add_layer("Hidden Notes", LayerKind::Image, Some(grp))
        .expect("add child_b");
    doc.set_layer_visible(child_b, false).expect("hide child_b");

    // 3 frames with distinct durations.
    doc.set_frame_duration(0, 80).expect("f0 duration");
    let f0 = doc.frame_id(0).expect("f0");
    let f1 = doc.add_frame(120).expect("f1");
    let f2 = doc.add_frame(160).expect("f2");

    // Paint on base_layer f0 and link to f1 (linked cel!).
    let px_a = match mode {
        ColorMode::Indexed4 | ColorMode::Indexed8 => PixelValue::Index(1),
        ColorMode::Rgba32 => PixelValue::Rgba(Rgba8::new(255, 64, 32, 255)),
    };
    let px_b = match mode {
        ColorMode::Indexed4 => PixelValue::Index(5),
        ColorMode::Indexed8 => PixelValue::Index(31),
        ColorMode::Rgba32 => PixelValue::Rgba(Rgba8::new(90, 220, 140, 180)),
    };

    doc.set_pixel(base_layer, f0, 2, 3, px_a).expect("px1");
    doc.set_pixel(base_layer, f0, 10, 7, px_b).expect("px2");
    doc.set_cel_opacity(base_layer, f0, 190)
        .expect("cel opacity");
    doc.link_cel(base_layer, f0, f1).expect("link f0->f1");
    doc.set_cel_opacity(base_layer, f1, 140)
        .expect("linked cel custom opacity");

    // Separate cel on child_a f2 and locked layer test.
    doc.set_pixel(child_a, f2, 0, 0, px_b).expect("child_a px");
    doc.set_pixel(child_a, f2, 31, 23, px_a)
        .expect("child_a px2");
    doc.set_layer_locked(child_a, true).expect("lock child_a");
    doc.set_layer_locked(grp, true).expect("lock grp");

    // Animation tags covering all directions.
    doc.add_tag("idle", 0, 1, TagDirection::Forward)
        .expect("idle tag");
    doc.add_tag("walk", 0, 2, TagDirection::PingPong)
        .expect("walk tag");
    doc.add_tag("recoil", 1, 2, TagDirection::Reverse)
        .expect("recoil tag");

    let mut metadata = OpixMetadata::new();
    metadata.insert("procgen.preset".to_string(), "red_rock_canyon".to_string());
    metadata.insert("procgen.seed".to_string(), "424242".to_string());
    metadata.insert("author".to_string(), "OwO Pixel".to_string());

    (doc, metadata)
}

fn assert_documents_equivalent(orig: &Document, decoded: &Document) {
    assert_eq!(orig.size(), decoded.size());
    assert_eq!(orig.color_mode(), decoded.color_mode());
    assert_eq!(orig.palette(), decoded.palette());
    assert_eq!(orig.wrap_x(), decoded.wrap_x());
    assert_eq!(orig.wrap_y(), decoded.wrap_y());
    assert_eq!(orig.layer_count(), decoded.layer_count());
    assert_eq!(orig.frames().len(), decoded.frames().len());
    for (a, b) in orig.frames().iter().zip(decoded.frames().iter()) {
        assert_eq!(a.duration_ms, b.duration_ms);
    }
    assert_eq!(orig.tags(), decoded.tags());

    // Composite every frame and compare pixel-for-pixel BLAKE3 hashes.
    for frame_idx in 0..orig.frames().len() {
        assert_eq!(
            orig.composite_frame_hash(frame_idx).expect("orig hash"),
            decoded
                .composite_frame_hash(frame_idx)
                .expect("decoded hash"),
            "frame {frame_idx} composited hash mismatch"
        );
    }

    // Verify layer hierarchy & attributes in pre-order.
    fn collect_layers(
        doc: &Document,
        ids: &[owo_pixel_core::LayerId],
        out: &mut Vec<owo_pixel_core::Layer>,
    ) {
        for &id in ids {
            let layer = doc.layer(id).expect("layer exists");
            out.push(layer.clone());
            collect_layers(doc, layer.children(), out);
        }
    }
    let mut orig_layers = Vec::new();
    let mut dec_layers = Vec::new();
    collect_layers(orig, orig.root_layers(), &mut orig_layers);
    collect_layers(decoded, decoded.root_layers(), &mut dec_layers);
    assert_eq!(orig_layers.len(), dec_layers.len());
    for (a, b) in orig_layers.iter().zip(dec_layers.iter()) {
        assert_eq!(a.name(), b.name());
        assert_eq!(a.kind(), b.kind());
        assert_eq!(a.visible(), b.visible());
        assert_eq!(a.locked(), b.locked());
        assert_eq!(a.opacity(), b.opacity());
        assert_eq!(a.blend_mode(), b.blend_mode());
        assert_eq!(a.children().len(), b.children().len());
    }

    // Verify linked cel ref-count preservation on base layer f0 & f1.
    let orig_base = orig.root_layers()[0];
    let dec_base = decoded.root_layers()[0];
    let dec_f0 = decoded.frame_id(0).expect("dec f0");
    let dec_f1 = decoded.frame_id(1).expect("dec f1");
    let orig_f0 = orig.frame_id(0).expect("orig f0");
    let orig_f1 = orig.frame_id(1).expect("orig f1");
    if let (Some(oc0), Some(oc1)) = (orig.cel(orig_base, orig_f0), orig.cel(orig_base, orig_f1)) {
        let dc0 = decoded.cel(dec_base, dec_f0).expect("dec cel f0");
        let dc1 = decoded.cel(dec_base, dec_f1).expect("dec cel f1");
        assert_eq!(oc0.opacity, dc0.opacity);
        assert_eq!(oc1.opacity, dc1.opacity);
        if oc0.data_id == oc1.data_id {
            assert_eq!(dc0.data_id, dc1.data_id, "linked cel must remain linked");
            assert_eq!(decoded.cel_ref_count(dc0.data_id), 2);
        }
    }

    decoded
        .validate_invariants()
        .expect("decoded invariants valid");
}

#[test]
fn round_trip_preserves_indexed4_indexed8_and_rgba32() {
    for mode in [ColorMode::Indexed4, ColorMode::Indexed8, ColorMode::Rgba32] {
        let (doc, metadata) = build_rich_document(mode);
        let bytes = encode_opix(&doc, &metadata).expect("encode_opix");
        assert!(bytes.starts_with(OPIX_MAGIC_V1));
        assert!(bytes.len() > OPIX_MAGIC_V1.len() + 32);

        let decoded = decode_opix(&bytes, &OpixDecodeLimits::default()).expect("decode_opix");
        assert_eq!(decoded.metadata, metadata);
        assert_documents_equivalent(&doc, &decoded.document);

        // Canonical re-encode must be byte-for-byte identical!
        let reencoded = encode_opix(&decoded.document, &decoded.metadata).expect("re-encode");
        assert_eq!(bytes, reencoded, "re-encoded .opix must be canonical");
    }
}

#[test]
fn rejects_invalid_magic_and_corrupted_digest() {
    let doc =
        Document::new(CanvasSize::new(16, 16).expect("size"), ColorMode::Rgba32).expect("new doc");
    let bytes = encode_document(&doc).expect("encode");

    // Bad magic with recomputed digest -> InvalidMagic.
    let mut bad_magic = bytes.clone();
    bad_magic[0] = b'X';
    let digest = blake3::hash(&bad_magic[..bad_magic.len() - 32]);
    let n = bad_magic.len();
    bad_magic[n - 32..].copy_from_slice(digest.as_bytes());
    assert!(matches!(
        decode_opix(&bad_magic, &OpixDecodeLimits::default()),
        Err(IoError::InvalidMagic)
    ));

    // Single bit flip in payload -> DigestMismatch.
    let mut flipped = bytes.clone();
    flipped[10] ^= 0x01;
    assert!(matches!(
        decode_opix(&flipped, &OpixDecodeLimits::default()),
        Err(IoError::DigestMismatch)
    ));

    // Single bit flip in digest -> DigestMismatch.
    let mut flipped_digest = bytes.clone();
    let last = flipped_digest.len() - 1;
    flipped_digest[last] ^= 0x80;
    assert!(matches!(
        decode_opix(&flipped_digest, &OpixDecodeLimits::default()),
        Err(IoError::DigestMismatch)
    ));
}

#[test]
fn enforces_pre_allocation_dimension_and_cel_budget_caps() {
    let mut doc =
        Document::new(CanvasSize::new(64, 64).expect("size"), ColorMode::Rgba32).expect("new doc");
    let lid = doc.root_layers()[0];
    let fid = doc.frame_id(0).expect("f0");
    let buf = Rgba32Buffer::new_filled(64, 64, Rgba8::new(1, 2, 3, 255)).expect("buf");
    doc.put_cel(lid, fid, 0, 0, PixelBuffer::Rgba32(buf))
        .expect("put_cel");
    let bytes = encode_document(&doc).expect("encode");

    // Tight cel byte budget rejects before decompression (64*64*4 = 16384 bytes > 1024).
    let tight_budget = OpixDecodeLimits {
        max_decompressed_cel_bytes: 1024,
        ..OpixDecodeLimits::default()
    };
    assert!(matches!(
        decode_opix(&bytes, &tight_budget),
        Err(IoError::LimitExceeded {
            kind: "decompressed_cel_bytes",
            ..
        })
    ));

    // Tight canvas dimension limit rejects before allocation.
    let tight_dims = OpixDecodeLimits {
        document: DocumentLimits::new(32, 32, 16, 16).expect("limits"),
        ..OpixDecodeLimits::default()
    };
    assert!(matches!(
        decode_opix(&bytes, &tight_dims),
        Err(IoError::LimitExceeded {
            kind: "canvas_width",
            ..
        })
    ));
}

#[test]
fn erased_empty_cel_and_oversized_rgba_palette_are_handled_cleanly() {
    // 1. Erasing the last opaque pixel via set_pixel leaves an all-transparent cel in Document;
    //    encode_opix skips it so round-trip never fails or diverges.
    let mut doc =
        Document::new(CanvasSize::new(16, 16).expect("size"), ColorMode::Rgba32).expect("doc");
    let lid = doc.root_layers()[0];
    let fid = doc.frame_id(0).expect("f0");
    doc.set_pixel(lid, fid, 3, 3, PixelValue::Rgba(Rgba8::WHITE))
        .expect("paint");
    doc.set_pixel(lid, fid, 3, 3, PixelValue::Rgba(Rgba8::TRANSPARENT))
        .expect("erase");
    let bytes = encode_document(&doc).expect("encode after erase");
    let decoded = decode_opix(&bytes, &OpixDecodeLimits::default()).expect("decode after erase");
    assert_eq!(
        doc.composite_frame_hash(0).expect("orig"),
        decoded.document.composite_frame_hash(0).expect("decoded")
    );

    // 2. Rgba32 palette exceeding 256 entries fails closed on encode (matching decode cap).
    let oversized = Palette::new(ColorMode::Rgba32, vec![Rgba8::WHITE; 257], None)
        .expect("core allows >256 rgba palette");
    doc.set_palette(oversized).expect("set palette");
    assert!(matches!(
        encode_document(&doc),
        Err(IoError::LimitExceeded {
            kind: "palette_entries",
            limit: 256,
            requested: 257,
        })
    ));
}
