use owo_pixel_core::{
    BlendMode, CanvasSize, ColorMode, Document, DocumentLimits, LayerKind, Palette, PixelValue,
    Rgba8, TagDirection,
};
use owo_pixel_io::{OpixDecodeLimits, OpixMetadata, decode_opix, encode_opix};

fn build_canonical_sim_fixture() -> (Document, OpixMetadata) {
    let mut doc = Document::new_with_limits(
        CanvasSize::new(64, 64).expect("64x64"),
        ColorMode::Indexed8,
        DocumentLimits::strict_max(),
    )
    .expect("new doc");
    doc.set_wrap(true, true);

    let mut entries = vec![Rgba8::TRANSPARENT; 16];
    for (i, slot) in entries.iter_mut().enumerate().skip(1) {
        let v = (i as u8).wrapping_mul(17);
        *slot = Rgba8::new(v, 255u8.wrapping_sub(v), v ^ 0x5A, 255);
    }
    doc.set_palette(Palette::new(ColorMode::Indexed8, entries, Some(0)).expect("palette"))
        .expect("set palette");

    let base = doc.root_layers()[0];
    let grp = doc
        .add_layer("Biome Stack", LayerKind::Group, None)
        .expect("group");
    doc.set_layer_blend_mode(grp, BlendMode::Overlay)
        .expect("blend");
    let detail = doc
        .add_layer("Strata", LayerKind::Image, Some(grp))
        .expect("detail");
    doc.set_layer_opacity(detail, 210).expect("opacity");

    let f0 = doc.frame_id(0).expect("f0");
    let f1 = doc.add_frame(125).expect("f1");
    let f2 = doc.add_frame(250).expect("f2");

    // Deterministic procedural pattern across base and detail layers.
    for y in 0..32i32 {
        for x in 0..32i32 {
            let idx = (((x * 7 + y * 13) & 0x0F) as u8).max(1);
            doc.set_pixel(base, f0, x, y, PixelValue::Index(idx))
                .expect("base px");
            if (x + y) % 3 == 0 {
                doc.set_pixel(detail, f2, x + 16, y + 16, PixelValue::Index(idx))
                    .expect("detail px");
            }
        }
    }
    doc.link_cel(base, f0, f1).expect("link f0->f1");
    doc.set_cel_opacity(base, f1, 180).expect("f1 opacity");
    doc.add_tag("loop", 0, 2, TagDirection::PingPong)
        .expect("tag");

    let mut meta = OpixMetadata::new();
    meta.insert("preset".to_string(), "red_rock_canyon".to_string());
    meta.insert("seed".to_string(), "0xC0FFEE42".to_string());
    meta.insert(
        "target_parity".to_string(),
        "aarch64-macos==x86_64-linux".to_string(),
    );

    (doc, meta)
}

#[test]
fn canonical_opix_bytes_are_deterministic_across_targets() {
    let (doc, meta) = build_canonical_sim_fixture();
    let encoded_a = encode_opix(&doc, &meta).expect("encode a");
    let encoded_b = encode_opix(&doc, &meta).expect("encode b");
    assert_eq!(
        encoded_a, encoded_b,
        "repeated encodes must be byte-identical"
    );

    let decoded = decode_opix(&encoded_a, &OpixDecodeLimits::default()).expect("decode");
    let encoded_c = encode_opix(&decoded.document, &decoded.metadata).expect("re-encode");
    assert_eq!(
        encoded_a, encoded_c,
        "round-trip re-encode must be byte-identical"
    );

    let hash_hex = blake3::hash(&encoded_a).to_hex().to_string();
    println!("OPIX_CANONICAL_LEN={}", encoded_a.len());
    println!("OPIX_CANONICAL_BLAKE3={hash_hex}");
    // Pinned canonical length & BLAKE3 digest verified identically on aarch64-apple-darwin
    // and x86_64-unknown-linux-gnu.
    assert_eq!(
        encoded_a.len(),
        781,
        "unexpected canonical .opix byte length"
    );
    assert_eq!(
        hash_hex, "683a4245267e55444cfb912207d055595f2d038d48383c542f6487348fb63c54",
        "canonical .opix BLAKE3 digest drifted across platforms"
    );
}
