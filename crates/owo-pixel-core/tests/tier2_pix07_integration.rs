use owo_pixel_core::{
    BlendMode, CanvasSize, ColorMode, CoreError, Document, MAX_ONION_SKIN_FRAMES, OnionSkinConfig,
    OnionSkinPlacement, PixelValue, Rgba8, TagDirection, TimelinePlayer, blend_pixel,
    composite_onion_skin, composite_onion_skin_in_tag,
};

fn build_four_frame_doc() -> Document {
    let mut doc =
        Document::new(CanvasSize::new(8, 8).expect("8x8"), ColorMode::Rgba32).expect("new doc");
    let layer = doc.root_layers()[0];
    let f0 = doc.frame_id(0).expect("f0");
    let f1 = doc.add_frame(100).expect("f1");
    let f2 = doc.add_frame(100).expect("f2");
    let f3 = doc.add_frame(100).expect("f3");

    // Paint distinct pixels on each frame at distinct coordinates plus a shared overlap pixel (4, 4).
    doc.set_pixel(
        layer,
        f0,
        0,
        0,
        PixelValue::Rgba(Rgba8::new(200, 200, 200, 255)),
    )
    .expect("p0");
    doc.set_pixel(
        layer,
        f0,
        4,
        4,
        PixelValue::Rgba(Rgba8::new(255, 0, 0, 255)),
    )
    .expect("p0 overlap");

    doc.set_pixel(
        layer,
        f1,
        1,
        0,
        PixelValue::Rgba(Rgba8::new(255, 255, 255, 255)),
    )
    .expect("p1");
    doc.set_pixel(
        layer,
        f1,
        4,
        4,
        PixelValue::Rgba(Rgba8::new(0, 255, 0, 255)),
    )
    .expect("p1 overlap");

    doc.set_pixel(
        layer,
        f2,
        2,
        0,
        PixelValue::Rgba(Rgba8::new(255, 255, 255, 255)),
    )
    .expect("p2");
    doc.set_pixel(
        layer,
        f2,
        4,
        4,
        PixelValue::Rgba(Rgba8::new(0, 0, 255, 255)),
    )
    .expect("p2 overlap");

    doc.set_pixel(
        layer,
        f3,
        3,
        0,
        PixelValue::Rgba(Rgba8::new(180, 180, 180, 255)),
    )
    .expect("p3");

    doc
}

#[test]
fn onion_skin_blends_prev_and_next_without_mutating_source_cels() {
    let doc = build_four_frame_doc();
    let before_doc = doc.clone();
    let before_hashes: Vec<[u8; 32]> = (0..4)
        .map(|i| doc.composite_frame_hash(i).expect("hash"))
        .collect();

    let cfg = OnionSkinConfig {
        prev_frames: 2,
        next_frames: 1,
        prev_tint: Rgba8::new(0, 0, 255, 255),
        next_tint: Rgba8::new(0, 255, 0, 255),
        tint_strength: 255,
        base_opacity: 128,
        opacity_step: 48,
        loop_range: false,
        placement: OnionSkinPlacement::Behind,
    };

    // Frame 2: prev frames are 1 (dist 1, opacity 128) and 0 (dist 2, opacity 80);
    // next frame is 3 (dist 1, opacity 128).
    let out = composite_onion_skin(&doc, 2, &cfg).expect("onion skin");

    // Current frame pixel at (2, 0) is opaque white, untouched by ghosts behind it.
    assert_eq!(out.get(2, 0).expect("px"), Rgba8::new(255, 255, 255, 255));

    // Overlap pixel at (4, 4) has opaque blue from current frame 2 on top (Behind mode).
    assert_eq!(out.get(4, 4).expect("overlap"), Rgba8::new(0, 0, 255, 255));

    // Prev frame 1 ghost at (1, 0): full blue tint (strength 255) at opacity 128.
    let expected_p1 = blend_pixel(
        BlendMode::Normal,
        Rgba8::TRANSPARENT,
        Rgba8::new(0, 0, 255, 255),
        128,
    );
    assert_eq!(out.get(1, 0).expect("p1 ghost"), expected_p1);

    // Prev frame 0 ghost at (0, 0): full blue tint at opacity 128 - 48 = 80.
    let expected_p0 = blend_pixel(
        BlendMode::Normal,
        Rgba8::TRANSPARENT,
        Rgba8::new(0, 0, 255, 255),
        80,
    );
    assert_eq!(out.get(0, 0).expect("p0 ghost"), expected_p0);

    // Next frame 3 ghost at (3, 0): full green tint at opacity 128.
    let expected_p3 = blend_pixel(
        BlendMode::Normal,
        Rgba8::TRANSPARENT,
        Rgba8::new(0, 255, 0, 255),
        128,
    );
    assert_eq!(out.get(3, 0).expect("p3 ghost"), expected_p3);

    // Verify source document and every frame hash are 100% unmutated.
    assert_eq!(doc, before_doc);
    let after_hashes: Vec<[u8; 32]> = (0..4)
        .map(|i| doc.composite_frame_hash(i).expect("hash"))
        .collect();
    assert_eq!(before_hashes, after_hashes);
}

#[test]
fn onion_skin_in_front_overlays_current_frame() {
    let doc = build_four_frame_doc();
    let cfg = OnionSkinConfig {
        prev_frames: 1,
        next_frames: 0,
        prev_tint: Rgba8::new(255, 0, 0, 255),
        next_tint: Rgba8::new(0, 255, 0, 255),
        tint_strength: 255,
        base_opacity: 128,
        opacity_step: 32,
        loop_range: false,
        placement: OnionSkinPlacement::InFront,
    };

    // Frame 2 overlap pixel (4,4) is pure blue (0,0,255,255); frame 1 ghost (red tinted, opacity 128) composites ON TOP.
    let out = composite_onion_skin(&doc, 2, &cfg).expect("in-front");
    let expected = blend_pixel(
        BlendMode::Normal,
        Rgba8::new(0, 0, 255, 255),
        Rgba8::new(255, 0, 0, 255),
        128,
    );
    assert_eq!(out.get(4, 4).expect("overlap"), expected);
}

#[test]
fn onion_skin_loop_range_and_tag_scoping_and_zero_ghosts_identity() {
    let mut doc = build_four_frame_doc();
    doc.add_tag("mid", 1, 2, TagDirection::Forward)
        .expect("add mid");

    // Zero ghost frames matches composite_frame bit-for-bit.
    let disabled = OnionSkinConfig {
        prev_frames: 0,
        next_frames: 0,
        ..OnionSkinConfig::default()
    };
    assert_eq!(
        composite_onion_skin(&doc, 1, &disabled).expect("disabled"),
        doc.composite_frame(1).expect("base")
    );

    // Tag-scoped loop_range=true on tag "mid" (frames 1..=2) at frame 1:
    // prev wraps to frame 2 (NOT frame 0!), next is frame 2.
    let tag_loop = OnionSkinConfig {
        prev_frames: 1,
        next_frames: 0,
        prev_tint: Rgba8::new(0, 0, 255, 255),
        tint_strength: 255,
        base_opacity: 100,
        opacity_step: 20,
        loop_range: true,
        placement: OnionSkinPlacement::Behind,
        ..OnionSkinConfig::default()
    };
    let out = composite_onion_skin_in_tag(&doc, 1, Some("mid"), &tag_loop).expect("tag onion");
    // Frame 0 pixel (0,0) must NOT appear; frame 2 pixel (2,0) MUST appear as prev ghost!
    assert_eq!(out.get(0, 0).expect("f0 absent"), Rgba8::TRANSPARENT);
    assert_eq!(
        out.get(2, 0).expect("f2 wrapped prev"),
        blend_pixel(
            BlendMode::Normal,
            Rgba8::TRANSPARENT,
            Rgba8::new(0, 0, 255, 255),
            100
        )
    );

    // Shared TimelinePlayer render_current_frame matches composite_onion_skin_in_tag identically.
    let mut player = TimelinePlayer::new();
    player.set_tag(&doc, Some("mid")).expect("set mid");
    let rendered = player
        .render_current_frame(&doc, Some(&tag_loop))
        .expect("render current");
    assert_eq!(rendered, out);
}

#[test]
fn onion_skin_rejects_excessive_frame_counts() {
    let doc = build_four_frame_doc();
    let bad = OnionSkinConfig {
        prev_frames: MAX_ONION_SKIN_FRAMES + 1,
        ..OnionSkinConfig::default()
    };
    assert_eq!(
        composite_onion_skin(&doc, 0, &bad),
        Err(CoreError::LimitExceeded {
            kind: "onion_skin_frames",
            limit: usize::from(MAX_ONION_SKIN_FRAMES),
            requested: usize::from(MAX_ONION_SKIN_FRAMES) + 1,
        })
    );
}

#[test]
fn onion_skin_loop_range_deduplicates_wrapped_ghosts() {
    let mut doc = build_four_frame_doc();
    doc.add_tag("pair", 1, 2, TagDirection::Forward)
        .expect("add pair");

    // 2-frame range (frames 1..=2), prev_frames=4 and next_frames=4 with loop_range=true:
    // Frame 2 must be composited ONCE (nearest distance=1, prev_tint, opacity=120), never stacked.
    let cfg = OnionSkinConfig {
        prev_frames: 4,
        next_frames: 4,
        prev_tint: Rgba8::new(0, 0, 255, 255),
        next_tint: Rgba8::new(0, 255, 0, 255),
        tint_strength: 255,
        base_opacity: 120,
        opacity_step: 10,
        loop_range: true,
        placement: OnionSkinPlacement::Behind,
    };
    let out = composite_onion_skin_in_tag(&doc, 1, Some("pair"), &cfg).expect("dedup onion");
    let expected = blend_pixel(
        BlendMode::Normal,
        Rgba8::TRANSPARENT,
        Rgba8::new(0, 0, 255, 255),
        120,
    );
    assert_eq!(out.get(2, 0).expect("f2 single ghost"), expected);
}
