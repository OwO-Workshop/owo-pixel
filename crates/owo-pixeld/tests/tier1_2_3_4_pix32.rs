//! 4-Tier verification suite (RULE-030) for Issue #32:
//! Selection tools (Marquee/Lasso/Magic Wand + clipping), Symmetry (X/Y/Quad),
//! Bayer Dither (2x2/4x4/8x8), and toroidal 3x3 Tile-Wrap in `owo-pixeld`.

use owo_pixeld::config::PixelConfig;
use owo_pixeld::engine::{PixelEngine, TranscriptStep};
use owo_pixeld::parity::{
    ToolTier, find_by_cli_subcommand, find_by_ctl_command, find_by_mcp_name,
    verify_parity_invariants,
};
use serde_json::{Map, Value, json};

fn map(val: Value) -> Map<String, Value> {
    match val {
        Value::Object(m) => m,
        _ => panic!("expected json object"),
    }
}

fn new_engine() -> PixelEngine {
    PixelEngine::new(PixelConfig::default(), vec![]).expect("create engine")
}

fn create_doc(engine: &mut PixelEngine, doc_id: &str, w: u16, h: u16) {
    engine
        .dispatch_command(
            "pixel.doc_create",
            &map(json!({
                "doc_id": doc_id,
                "width": w,
                "height": h,
                "color_mode": "rgba32",
                "actor": "human",
            })),
            100,
        )
        .expect("doc_create");
}

fn read_pixel(engine: &mut PixelEngine, doc_id: &str, x: u16, y: u16) -> Value {
    let (res, _) = engine
        .dispatch_command(
            "pixel.read_region",
            &map(json!({
                "doc_id": doc_id,
                "x": x,
                "y": y,
                "w": 1,
                "h": 1,
            })),
            200,
        )
        .expect("read_region");
    res["pixels"][0].clone()
}

#[test]
fn tier1_parity_registers_selection_op_and_draw_modifiers() {
    verify_parity_invariants().expect("parity invariants");

    let sel = find_by_ctl_command("pixel.selection_op").expect("pixel.selection_op in parity");
    assert_eq!(sel.id, "selection_op");
    assert_eq!(sel.cli_subcommand, "selection-op");
    assert_eq!(sel.mcp_tool, "owo_pixel_selection_op");
    assert_eq!(sel.tier, ToolTier::WorkspaceWrite);
    assert_eq!(
        find_by_mcp_name("owo_pixel_selection_op").map(|s| s.id),
        Some("selection_op")
    );
    assert_eq!(
        find_by_cli_subcommand("selection-op").map(|s| s.id),
        Some("selection_op")
    );

    let draw = find_by_ctl_command("pixel.paint_batch").expect("draw in parity");
    let schema = draw.input_schema();
    let props = schema["properties"].as_object().expect("draw properties");
    assert!(
        props.contains_key("mirror_mode"),
        "draw schema missing mirror_mode"
    );
    assert!(
        props.contains_key("dither_mode"),
        "draw schema missing dither_mode"
    );
    assert!(
        props.contains_key("tile_wrap"),
        "draw schema missing tile_wrap"
    );
}

#[test]
fn tier2_selection_ops_and_strict_clipping_on_paint_and_procgen() {
    let mut engine = new_engine();
    create_doc(&mut engine, "d1", 16, 16);

    // 1. Marquee selection: [2..6, 2..6) => 16 pixels
    let (res, evs) = engine
        .dispatch_command(
            "pixel.selection_op",
            &map(json!({
                "doc_id": "d1",
                "actor": "human",
                "op": "marquee",
                "x": 2,
                "y": 2,
                "w": 4,
                "h": 4,
            })),
            110,
        )
        .expect("marquee");
    assert_eq!(res["active"], json!(true));
    assert_eq!(res["selected_count"], json!(16));
    assert_eq!(evs.len(), 1);

    // 2. Paint both inside (3,3) and outside (0,0) -> strictly clips (0,0)
    let (paint_res, _) = engine
        .dispatch_command(
            "pixel.paint_batch",
            &map(json!({
                "doc_id": "d1",
                "actor": "human",
                "edits": [
                    { "x": 3, "y": 3, "rgba": [200, 168, 107, 255] },
                    { "x": 0, "y": 0, "rgba": [255, 0, 0, 255] }
                ]
            })),
            120,
        )
        .expect("clipped paint");
    assert_eq!(paint_res["clipped_edits"], json!(1));
    assert_eq!(
        read_pixel(&mut engine, "d1", 3, 3),
        json!([200, 168, 107, 255])
    );
    assert_eq!(read_pixel(&mut engine, "d1", 0, 0), json!([0, 0, 0, 0]));

    // 3. Procgen Apply respects selection clipping (unselected (0,0) stays transparent)
    engine
        .dispatch_command(
            "pixel.noise_generate",
            &map(json!({
                "doc_id": "d1",
                "actor": "human",
                "preset": "rock",
                "seed": 42,
                "dither": "bayer4x4",
                "clut_bits": 4
            })),
            130,
        )
        .expect("clipped procgen");
    assert_eq!(
        read_pixel(&mut engine, "d1", 0, 0),
        json!([0, 0, 0, 0]),
        "unselected pixel must stay untouched after procgen"
    );
    let inside = read_pixel(&mut engine, "d1", 2, 2);
    assert_eq!(
        inside[3],
        json!(255),
        "selected pixel must receive procgen output"
    );

    // 4. Invert selection -> 256 - 16 = 240 pixels
    let (inv, _) = engine
        .dispatch_command(
            "pixel.selection_op",
            &map(json!({ "doc_id": "d1", "actor": "human", "op": "invert" })),
            140,
        )
        .expect("invert");
    assert_eq!(inv["selected_count"], json!(240));

    // 5. Clear selection -> active = false, count = 0
    let (clr, _) = engine
        .dispatch_command(
            "pixel.selection_op",
            &map(json!({ "doc_id": "d1", "actor": "human", "op": "clear" })),
            150,
        )
        .expect("clear");
    assert_eq!(clr["active"], json!(false));
    assert_eq!(clr["selected_count"], json!(0));

    // 6. Lasso polygon selection
    let (lasso, _) = engine
        .dispatch_command(
            "pixel.selection_op",
            &map(json!({
                "doc_id": "d1",
                "actor": "human",
                "op": "lasso",
                "vertices": [[1, 1], [7, 1], [7, 7], [1, 7]]
            })),
            160,
        )
        .expect("lasso");
    assert_eq!(lasso["active"], json!(true));
    assert_eq!(lasso["selected_count"], json!(36));

    // 7. Magic wand (contiguous vs non-contiguous + tolerance)
    let (wand, _) = engine
        .dispatch_command(
            "pixel.selection_op",
            &map(json!({
                "doc_id": "d1",
                "actor": "human",
                "op": "wand",
                "x": 0,
                "y": 0,
                "contiguous": true,
                "tolerance": 0
            })),
            170,
        )
        .expect("wand");
    assert_eq!(wand["active"], json!(true));
    assert_eq!(wand["selected_count"], json!(240));
}

#[test]
fn tier2_symmetry_dither_and_toroidal_wrap_modifiers() {
    let mut engine = new_engine();
    create_doc(&mut engine, "d2", 16, 16);

    // Quad symmetry on (1, 2) => (1,2), (14,2), (1,13), (14,13)
    engine
        .dispatch_command(
            "pixel.paint_batch",
            &map(json!({
                "doc_id": "d2",
                "actor": "human",
                "mirror_mode": "quad",
                "edits": [{ "x": 1, "y": 2, "rgba": [10, 20, 30, 255] }]
            })),
            110,
        )
        .expect("quad symmetry");
    for (x, y) in [(1, 2), (14, 2), (1, 13), (14, 13)] {
        assert_eq!(
            read_pixel(&mut engine, "d2", x, y),
            json!([10, 20, 30, 255])
        );
    }

    // Toroidal wrap on (-1, -2) and (17, 18) => (15, 14) and (1, 2)
    engine
        .dispatch_command(
            "pixel.paint_batch",
            &map(json!({
                "doc_id": "d2",
                "actor": "human",
                "tile_wrap": true,
                "edits": [
                    { "x": -1, "y": -2, "rgba": [99, 88, 77, 255] },
                    { "x": 17, "y": 18, "rgba": [44, 55, 66, 255] }
                ]
            })),
            120,
        )
        .expect("toroidal wrap");
    assert_eq!(
        read_pixel(&mut engine, "d2", 15, 14),
        json!([99, 88, 77, 255])
    );
    assert_eq!(
        read_pixel(&mut engine, "d2", 1, 2),
        json!([44, 55, 66, 255])
    );

    // Ordered Bayer 2x2 dither at density 128: (0,0) t=0 -> primary, (1,0) t=2 -> secondary
    engine
        .dispatch_command(
            "pixel.paint_batch",
            &map(json!({
                "doc_id": "d2",
                "actor": "human",
                "dither_mode": "bayer2x2",
                "dither_density": 128,
                "secondary_rgba": [1, 2, 3, 255],
                "edits": [
                    { "x": 0, "y": 0, "rgba": [250, 240, 230, 255] },
                    { "x": 1, "y": 0, "rgba": [250, 240, 230, 255] },
                    { "x": 0, "y": 1, "rgba": [250, 240, 230, 255] },
                    { "x": 1, "y": 1, "rgba": [250, 240, 230, 255] }
                ]
            })),
            130,
        )
        .expect("bayer2x2 dither");
    // BAYER_2X2 = [[0, 2], [3, 1]]; t*256 < 128*4 (512) => t < 2 => (0,0) and (1,1) primary
    assert_eq!(
        read_pixel(&mut engine, "d2", 0, 0),
        json!([250, 240, 230, 255])
    );
    assert_eq!(read_pixel(&mut engine, "d2", 1, 0), json!([1, 2, 3, 255]));
    assert_eq!(read_pixel(&mut engine, "d2", 0, 1), json!([1, 2, 3, 255]));
    assert_eq!(
        read_pixel(&mut engine, "d2", 1, 1),
        json!([250, 240, 230, 255])
    );
}

#[test]
fn tier3_sim_deterministic_multi_tool_replay() {
    let steps = vec![
        TranscriptStep {
            now_ms: 100,
            command: "pixel.doc_create".into(),
            arguments: map(json!({ "doc_id": "sim", "width": 32, "height": 32, "actor": "human" })),
            expect_error_code: None,
        },
        TranscriptStep {
            now_ms: 110,
            command: "pixel.selection_op".into(),
            arguments: map(
                json!({ "doc_id": "sim", "actor": "human", "op": "marquee", "x": 4, "y": 4, "w": 16, "h": 16 }),
            ),
            expect_error_code: None,
        },
        TranscriptStep {
            now_ms: 120,
            command: "pixel.selection_op".into(),
            arguments: map(json!({ "doc_id": "sim", "actor": "human", "op": "invert" })),
            expect_error_code: None,
        },
        TranscriptStep {
            now_ms: 130,
            command: "pixel.paint_batch".into(),
            arguments: map(json!({
                "doc_id": "sim",
                "actor": "human",
                "mirror_mode": "quad",
                "dither_mode": "bayer4x4",
                "dither_density": 128,
                "secondary_rgba": [20, 30, 40, 255],
                "tile_wrap": true,
                "edits": [
                    { "x": -1, "y": -1, "rgba": [200, 168, 107, 255] },
                    { "x": 0, "y": 1, "rgba": [200, 168, 107, 255] },
                    { "x": 10, "y": 10, "rgba": [255, 0, 0, 255] }
                ]
            })),
            expect_error_code: None,
        },
        TranscriptStep {
            now_ms: 140,
            command: "pixel.noise_generate".into(),
            arguments: map(json!({
                "doc_id": "sim",
                "actor": "human",
                "preset": "sand",
                "seed": 1337,
                "dither": "bayer4x4",
                "clut_bits": 4
            })),
            expect_error_code: None,
        },
    ];

    let mut eng_a = new_engine();
    let mut eng_b = new_engine();
    let sum_a = eng_a.replay_transcript(&steps).expect("sim run A");
    let sum_b = eng_b.replay_transcript(&steps).expect("sim run B");
    assert_eq!(sum_a.state_blake3, sum_b.state_blake3);
    assert_eq!(
        read_pixel(&mut eng_a, "sim", 10, 10),
        json!([0, 0, 0, 0]),
        "unselected interior pixel must remain untouched"
    );
}

#[test]
fn tier4_fuzz_fail_closed_selection_and_modifiers() {
    let mut engine = new_engine();
    create_doc(&mut engine, "fz", 8, 8);

    // Invalid ops, invalid mirror/dither modes, oversized lasso, degenerate marquee
    assert!(
        engine
            .dispatch_command(
                "pixel.selection_op",
                &map(json!({ "doc_id": "fz", "actor": "human", "op": "bogus" })),
                100
            )
            .is_err()
    );
    assert!(
        engine
            .dispatch_command(
                "pixel.selection_op",
                &map(json!({ "doc_id": "fz", "actor": "human", "op": "marquee", "x": 0, "y": 0, "w": 0, "h": 4 })),
                101
            )
            .is_err()
    );
    assert!(
        engine
            .dispatch_command(
                "pixel.selection_op",
                &map(json!({ "doc_id": "fz", "actor": "human", "op": "lasso", "vertices": [[0, 0], [1, 1]] })),
                102
            )
            .is_err()
    );
    assert!(
        engine
            .dispatch_command(
                "pixel.paint_batch",
                &map(json!({
                    "doc_id": "fz",
                    "actor": "human",
                    "mirror_mode": "diagonal",
                    "edits": [{ "x": 0, "y": 0, "rgba": [1, 2, 3, 255] }]
                })),
                103
            )
            .is_err()
    );
    assert!(
        engine
            .dispatch_command(
                "pixel.paint_batch",
                &map(json!({
                    "doc_id": "fz",
                    "actor": "human",
                    "dither_mode": "floyd_steinberg",
                    "edits": [{ "x": 0, "y": 0, "rgba": [1, 2, 3, 255] }]
                })),
                104
            )
            .is_err()
    );

    // Extreme i32::MIN / i32::MAX coordinates must fail closed without overflow panic or wrapping in-bounds
    for mirror in ["none", "quad"] {
        let _ = engine.dispatch_command(
            "pixel.paint_batch",
            &map(json!({
                "doc_id": "fz",
                "actor": "human",
                "mirror_mode": mirror,
                "edits": [
                    { "x": i32::MIN, "y": i32::MIN, "rgba": [255, 0, 0, 255] },
                    { "x": i32::MAX, "y": i32::MAX, "rgba": [255, 0, 0, 255] }
                ]
            })),
            105,
        );
    }
    assert_eq!(read_pixel(&mut engine, "fz", 0, 0), json!([0, 0, 0, 0]));

    // Signed negative --x/--y accepted by CLI for wrapped selection-op
    let cli_inv = owo_pixeld::cli::parse_cli_invocation(&[
        "selection-op".into(),
        "--doc-id".into(),
        "fz".into(),
        "--op".into(),
        "marquee".into(),
        "--x".into(),
        "-2".into(),
        "--y".into(),
        "-2".into(),
        "--w".into(),
        "4".into(),
        "--h".into(),
        "4".into(),
        "--wrap".into(),
        "true".into(),
    ])
    .expect("cli selection-op accepts negative --x/--y");
    assert_eq!(cli_inv.arguments.get("x"), Some(&json!(-2)));
    assert_eq!(cli_inv.arguments.get("y"), Some(&json!(-2)));

    // Deterministic adversarial fuzz loop: lock selection to (0,0)..(3,3) and hammer with OOB/wrap/symmetry/dither
    engine
        .dispatch_command(
            "pixel.selection_op",
            &map(json!({ "doc_id": "fz", "actor": "human", "op": "marquee", "x": 0, "y": 0, "w": 4, "h": 4 })),
            110,
        )
        .expect("lock selection");

    let mirrors = ["none", "x", "y", "quad"];
    let dithers = ["none", "bayer2x2", "bayer4x4", "bayer8x8"];
    let mut rng: u64 = 0x5EED_0032_C0DE_1234;
    for i in 0..400u64 {
        rng = rng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let x = ((rng >> 16) as i32 % 24) - 8;
        let y = ((rng >> 32) as i32 % 24) - 8;
        let mirror = mirrors[(i as usize) % mirrors.len()];
        let dither = dithers[((i / 4) as usize) % dithers.len()];
        let wrap = (i & 1) == 0;
        let _ = engine.dispatch_command(
            "pixel.paint_batch",
            &map(json!({
                "doc_id": "fz",
                "actor": "human",
                "mirror_mode": mirror,
                "dither_mode": dither,
                "tile_wrap": wrap,
                "edits": [{ "x": x, "y": y, "rgba": [255, 128, 64, 255] }]
            })),
            200 + i,
        );
    }

    // Zero out-of-selection pixel leaks anywhere in [4..8, 0..8) or [0..8, 4..8)
    for y in 0..8u16 {
        for x in 0..8u16 {
            if x >= 4 || y >= 4 {
                assert_eq!(
                    read_pixel(&mut engine, "fz", x, y),
                    json!([0, 0, 0, 0]),
                    "out-of-selection leak at ({x}, {y})"
                );
            }
        }
    }
}
