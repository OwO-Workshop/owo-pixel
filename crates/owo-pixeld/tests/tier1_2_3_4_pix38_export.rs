//! 4-Tier verification tests for Issue #38 (`[PIX-FIX]`):
//! - Tier 1 (Unit): CLI & MCP parity schema validation for all export formats and preset flags.
//! - Tier 2 (Integration): `pixel.export_workspace` across every format & preset on fresh workspaces
//!   without a pre-existing `exports/` directory, plus fail-closed rejection of invalid combinations.
//! - Tier 3 (Sim): Deterministic byte-identical BLAKE3 verification across multi-frame, multi-layer,
//!   tagged documents.
//! - Tier 4 (Agent Fuzzing): Adversarial path & parameter fuzzing (symlinked `exports/`, nested
//!   symlinks, traversal, NUL/control chars, invalid preset params).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use owo_pixel_io::{
    AsepriteDecodeLimits, GIF89A_HEADER, OWO_ENGINE_LUT_BYTES, OpixDecodeLimits, PNG_SIGNATURE,
    load_aseprite, load_opix,
};
use owo_pixeld::cli::parse_cli_invocation;
use owo_pixeld::config::PixelConfig;
use owo_pixeld::engine::PixelEngine;
use owo_pixeld::parity::{find_by_cli_subcommand, verify_parity_invariants};
use serde_json::{Map, Value, json};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_ws(tag: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("owo_p38_{tag}_{}_{id}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp workspace");
    dir
}

fn map_from(val: Value) -> Map<String, Value> {
    match val {
        Value::Object(m) => m,
        _ => panic!("expected json object"),
    }
}

fn cli_args(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| (*s).to_owned()).collect()
}

fn create_multiframe_tagged_doc(engine: &mut PixelEngine, doc_id: &str) {
    engine
        .dispatch_command(
            "pixel.doc_create",
            &map_from(json!({
                "actor": "human",
                "doc_id": doc_id,
                "width": 16,
                "height": 16,
                "color_mode": "rgba32"
            })),
            1_000,
        )
        .expect("doc_create");

    // Add second layer and two extra frames (3 total frames)
    engine
        .dispatch_command(
            "pixel.layer_mutate",
            &map_from(json!({
                "actor": "human",
                "doc_id": doc_id,
                "op": "add",
                "name": "Highlights"
            })),
            1_010,
        )
        .expect("add layer");

    for i in 0..2 {
        engine
            .dispatch_command(
                "pixel.frame_mutate",
                &map_from(json!({
                    "actor": "human",
                    "doc_id": doc_id,
                    "op": "add",
                    "duration_ms": 80 + i * 20
                })),
                1_020 + i as u64,
            )
            .expect("add frame");
    }

    // Paint distinct pixels on each frame across both layers
    for (idx, rgba) in [
        ([200, 168, 107, 255], 1u32),
        ([80, 180, 240, 255], 2u32),
        ([220, 90, 90, 255], 3u32),
    ]
    .iter()
    .enumerate()
    {
        engine
            .dispatch_command(
                "pixel.paint_batch",
                &map_from(json!({
                    "actor": "human",
                    "doc_id": doc_id,
                    "layer_id": 1,
                    "frame_id": rgba.1,
                    "edits": [{ "x": idx, "y": idx, "rgba": rgba.0 }]
                })),
                1_030 + idx as u64,
            )
            .expect("paint frame");
    }

    // Add animation tag covering frames 1..=2 (2 frames)
    engine
        .dispatch_command(
            "pixel.frame_mutate",
            &map_from(json!({
                "actor": "human",
                "doc_id": doc_id,
                "op": "add_tag",
                "name": "walk",
                "from_frame": 1,
                "to_frame": 2,
                "direction": "forward"
            })),
            1_040,
        )
        .expect("add tag");
}

#[test]
fn tier1_cli_and_mcp_parity_accepts_all_export_formats_and_preset_flags() {
    verify_parity_invariants().expect("parity invariants");
    let spec = find_by_cli_subcommand("export").expect("export spec");
    let schema = spec.input_schema();
    let props = schema
        .get("properties")
        .and_then(Value::as_object)
        .expect("properties");

    for key in [
        "doc_id",
        "path",
        "format",
        "preset",
        "width",
        "height",
        "clut_bits",
        "emit_clut_json",
        "max_opaque_colors",
        "poses",
        "frames_per_pose",
        "frame_index",
        "tag",
        "loop",
    ] {
        assert!(props.contains_key(key), "missing export schema key: {key}");
    }

    // Parse CLI invocations for all presets
    let inv_clut = parse_cli_invocation(&cli_args(&[
        "export",
        "--doc-id",
        "d1",
        "--path",
        "exports/tex.png",
        "--preset",
        "owo_engine_clut",
        "--format",
        "png",
        "--width",
        "64",
        "--height",
        "64",
        "--clut-bits",
        "4",
        "--emit-clut-json",
        "true",
    ]))
    .expect("clut cli parse");
    assert_eq!(inv_clut.ctl_command, "pixel.export_workspace");
    assert_eq!(inv_clut.arguments["preset"], json!("owo_engine_clut"));
    assert_eq!(inv_clut.arguments["clut_bits"], json!(4));
    assert_eq!(inv_clut.arguments["emit_clut_json"], json!(true));

    let inv_buddy = parse_cli_invocation(&cli_args(&[
        "export",
        "--doc-id",
        "d2",
        "--path",
        "exports/buddy.png",
        "--preset",
        "owo_buddy",
        "--max-opaque-colors",
        "2",
        "--poses",
        "4",
        "--frames-per-pose",
        "8",
    ]))
    .expect("buddy cli parse");
    assert_eq!(inv_buddy.arguments["poses"], json!(4));
    assert_eq!(inv_buddy.arguments["frames_per_pose"], json!(8));

    let inv_gif = parse_cli_invocation(&cli_args(&[
        "export",
        "--doc-id",
        "d3",
        "--path",
        "exports/anim.gif",
        "--preset",
        "sprite_sheet",
        "--format",
        "gif",
        "--tag",
        "walk",
        "--loop",
        "false",
    ]))
    .expect("gif cli parse");
    assert_eq!(inv_gif.arguments["format"], json!("gif"));
    assert_eq!(inv_gif.arguments["loop"], json!(false));

    // Reject unknown argument via schema validation
    let err = parse_cli_invocation(&cli_args(&[
        "export",
        "--doc-id",
        "d1",
        "--path",
        "exports/a.png",
        "--args-json",
        r#"{"bogus_flag":1}"#,
    ]))
    .expect_err("unknown export arg must fail closed");
    assert_eq!(err.code(), "INVALID_PARAMS");
}

#[test]
fn tier2_export_workspace_all_formats_and_presets_on_fresh_workspace() {
    let ws = temp_ws("t2_all");
    assert!(
        !ws.join("exports").exists(),
        "fresh workspace has no exports/"
    );

    let mut engine = PixelEngine::new(PixelConfig::default(), vec![ws.clone()]).expect("engine");
    create_multiframe_tagged_doc(&mut engine, "multi");

    // 1. Native .opix into fresh exports/ subdir
    let (res_opix, _) = engine
        .dispatch_command(
            "pixel.export_workspace",
            &map_from(json!({
                "actor": "human",
                "doc_id": "multi",
                "preset": "opix",
                "format": "opix",
                "path": "exports/project.opix"
            })),
            2_000,
        )
        .expect("export opix");
    assert_eq!(res_opix["format"], "opix");
    let loaded_opix = load_opix(
        &ws.join("exports/project.opix"),
        &OpixDecodeLimits::default(),
        Some(&ws),
    )
    .expect("decode exported opix");
    assert_eq!(loaded_opix.document.frames().len(), 3);

    // 2. Plain single-frame PNG
    engine
        .dispatch_command(
            "pixel.export_workspace",
            &map_from(json!({
                "actor": "human",
                "doc_id": "multi",
                "format": "png",
                "path": "exports/single/frame0.png"
            })),
            2_010,
        )
        .expect("export single png");
    let png_bytes = fs::read(ws.join("exports/single/frame0.png")).expect("read png");
    assert!(png_bytes.starts_with(&PNG_SIGNATURE));

    // 3. Animated GIF89a with tag
    let (res_gif, _) = engine
        .dispatch_command(
            "pixel.export_workspace",
            &map_from(json!({
                "actor": "human",
                "doc_id": "multi",
                "preset": "sprite_sheet",
                "format": "gif",
                "tag": "walk",
                "loop": true,
                "path": "exports/walk.gif"
            })),
            2_020,
        )
        .expect("export gif");
    assert_eq!(res_gif["format"], "gif");
    let gif_bytes = fs::read(ws.join("exports/walk.gif")).expect("read gif");
    assert!(gif_bytes.starts_with(GIF89A_HEADER));

    // 4. Aseprite JSON atlas + sidecar PNG (tagged)
    let (res_json, _) = engine
        .dispatch_command(
            "pixel.export_workspace",
            &map_from(json!({
                "actor": "human",
                "doc_id": "multi",
                "preset": "sprite_sheet",
                "format": "json",
                "tag": "walk",
                "path": "exports/atlas/walk.json"
            })),
            2_030,
        )
        .expect("export json");
    assert_eq!(res_json["frame_count"], 2);
    assert_eq!(res_json["sheet_width"], 32);
    let atlas_val: Value =
        serde_json::from_slice(&fs::read(ws.join("exports/atlas/walk.json")).expect("read json"))
            .expect("parse atlas json");
    assert_eq!(atlas_val["frames"].as_array().unwrap().len(), 2);
    assert!(
        fs::read(ws.join("exports/atlas/walk.png"))
            .expect("read sidecar png")
            .starts_with(&PNG_SIGNATURE)
    );

    // 4b. Reverse & PingPong tagged JSON exports expand frames once and record forward direction
    engine
        .dispatch_command(
            "pixel.frame_mutate",
            &map_from(json!({
                "actor": "human",
                "doc_id": "multi",
                "op": "add_tag",
                "name": "bounce",
                "from_frame": 0,
                "to_frame": 2,
                "direction": "pingpong"
            })),
            2_035,
        )
        .expect("add pingpong tag");
    let (res_pp, _) = engine
        .dispatch_command(
            "pixel.export_workspace",
            &map_from(json!({
                "actor": "human",
                "doc_id": "multi",
                "preset": "sprite_sheet",
                "format": "json",
                "tag": "bounce",
                "path": "exports/atlas/bounce.json"
            })),
            2_036,
        )
        .expect("export pingpong json");
    assert_eq!(res_pp["frame_count"], 4); // 0, 1, 2, 1
    let pp_atlas: Value =
        serde_json::from_slice(&fs::read(ws.join("exports/atlas/bounce.json")).expect("read pp"))
            .expect("parse pp");
    assert_eq!(pp_atlas["meta"]["frameTags"][0]["direction"], "forward");

    // 5. Multi-frame sprite_sheet PNG (all 3 frames)
    let (res_sheet, _) = engine
        .dispatch_command(
            "pixel.export_workspace",
            &map_from(json!({
                "actor": "human",
                "doc_id": "multi",
                "preset": "sprite_sheet",
                "format": "png",
                "path": "exports/sheet.png"
            })),
            2_040,
        )
        .expect("export sprite_sheet png");
    assert_eq!(res_sheet["frame_count"], 3);
    assert_eq!(res_sheet["sheet_width"], 48);

    // 6. Native .aseprite binary
    engine
        .dispatch_command(
            "pixel.export_workspace",
            &map_from(json!({
                "actor": "human",
                "doc_id": "multi",
                "preset": "aseprite",
                "format": "aseprite",
                "path": "exports/project.aseprite"
            })),
            2_050,
        )
        .expect("export aseprite");
    let ase = load_aseprite(
        &ws.join("exports/project.aseprite"),
        &AsepriteDecodeLimits::default(),
        Some(&ws),
    )
    .expect("decode exported aseprite");
    assert_eq!(ase.document.frames().len(), 3);

    // 7. OwO Engine CLUT (64x64 4-bit indexed with sidecar JSON + 1024-byte LUT)
    engine
        .dispatch_command(
            "pixel.doc_create",
            &map_from(json!({
                "actor": "human",
                "doc_id": "clut64",
                "width": 64,
                "height": 64,
                "color_mode": "indexed4"
            })),
            2_060,
        )
        .expect("create clut64");
    engine
        .dispatch_command(
            "pixel.noise_generate",
            &map_from(json!({
                "actor": "human",
                "doc_id": "clut64",
                "preset": "rock",
                "seed": 1337,
                "clut_bits": 4
            })),
            2_070,
        )
        .expect("noise clut64");
    let (res_clut, _) = engine
        .dispatch_command(
            "pixel.export_workspace",
            &map_from(json!({
                "actor": "human",
                "doc_id": "clut64",
                "preset": "owo_engine_clut",
                "format": "png",
                "width": 64,
                "height": 64,
                "clut_bits": 4,
                "emit_clut_json": true,
                "path": "exports/clut/rock_64.png"
            })),
            2_080,
        )
        .expect("export owo_engine_clut");
    assert_eq!(res_clut["clut_bits"], 4);
    assert!(
        fs::read(ws.join("exports/clut/rock_64.png"))
            .expect("read clut png")
            .starts_with(&PNG_SIGNATURE)
    );
    assert_eq!(
        fs::read(ws.join("exports/clut/rock_64.lut.bin"))
            .expect("read lut")
            .len(),
        OWO_ENGINE_LUT_BYTES
    );
    let clut_meta: Value = serde_json::from_slice(
        &fs::read(ws.join("exports/clut/rock_64.json")).expect("read clut json"),
    )
    .expect("parse clut json");
    assert_eq!(clut_meta["paletteLutEntries"], 256);

    // emit_clut_json: false writes PNG only
    engine
        .dispatch_command(
            "pixel.export_workspace",
            &map_from(json!({
                "actor": "human",
                "doc_id": "clut64",
                "preset": "owo_engine_clut",
                "format": "png",
                "clut_bits": 4,
                "emit_clut_json": false,
                "path": "exports/clut_only/rock_64.png"
            })),
            2_085,
        )
        .expect("export clut png-only");
    assert!(ws.join("exports/clut_only/rock_64.png").exists());
    assert!(!ws.join("exports/clut_only/rock_64.json").exists());

    // 8. 16x16 OwO Spec Buddy (32 frames, <= 2 opaque colors per frame)
    engine
        .dispatch_command(
            "pixel.doc_create",
            &map_from(json!({
                "actor": "human",
                "doc_id": "buddy",
                "width": 16,
                "height": 16,
                "color_mode": "rgba32"
            })),
            2_090,
        )
        .expect("create buddy");
    for f in 1..32u64 {
        engine
            .dispatch_command(
                "pixel.frame_mutate",
                &map_from(json!({
                    "actor": "human",
                    "doc_id": "buddy",
                    "op": "add",
                    "duration_ms": 125
                })),
                2_100 + f,
            )
            .expect("add buddy frame");
    }
    engine
        .dispatch_command(
            "pixel.paint_batch",
            &map_from(json!({
                "actor": "human",
                "doc_id": "buddy",
                "layer_id": 1,
                "frame_id": 1,
                "edits": [
                    { "x": 4, "y": 4, "rgba": [200, 168, 107, 255] },
                    { "x": 5, "y": 4, "rgba": [240, 230, 210, 255] }
                ]
            })),
            2_140,
        )
        .expect("paint buddy");
    let (res_buddy, _) = engine
        .dispatch_command(
            "pixel.export_workspace",
            &map_from(json!({
                "actor": "human",
                "doc_id": "buddy",
                "preset": "owo_buddy",
                "format": "png",
                "width": 16,
                "height": 16,
                "max_opaque_colors": 2,
                "poses": 4,
                "frames_per_pose": 8,
                "path": "exports/buddy/hero.png"
            })),
            2_150,
        )
        .expect("export owo_buddy");
    assert_eq!(res_buddy["frame_count"], 32);
    assert!(
        fs::read(ws.join("exports/buddy/hero.png"))
            .expect("read buddy png")
            .starts_with(&PNG_SIGNATURE)
    );
    assert!(ws.join("exports/buddy/hero.json").exists());

    // 9. Fail-closed validation of conflicting/invalid preset parameters
    let bad_cases = [
        json!({ "actor": "human", "doc_id": "multi", "preset": "bogus", "path": "exports/x.png" }),
        json!({ "actor": "human", "doc_id": "clut64", "preset": "owo_engine_clut", "format": "gif", "path": "exports/x.gif" }),
        json!({ "actor": "human", "doc_id": "clut64", "preset": "owo_engine_clut", "clut_bits": 8, "path": "exports/x.png" }),
        json!({ "actor": "human", "doc_id": "clut64", "preset": "owo_engine_clut", "width": 32, "path": "exports/x.png" }),
        json!({ "actor": "human", "doc_id": "buddy", "preset": "owo_buddy", "poses": 3, "path": "exports/x.png" }),
        json!({ "actor": "human", "doc_id": "multi", "preset": "sprite_sheet", "format": "png", "tag": "nope", "path": "exports/x.png" }),
    ];
    for (idx, case) in bad_cases.iter().enumerate() {
        let err = engine
            .dispatch_command(
                "pixel.export_workspace",
                &map_from(case.clone()),
                2_200 + idx as u64,
            )
            .expect_err("invalid preset params must fail closed");
        assert_eq!(err.code(), "INVALID_PARAMS", "case {idx}: {err:?}");
    }

    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn tier3_sim_deterministic_byte_identical_exports() {
    let ws_a = temp_ws("t3_a");
    let ws_b = temp_ws("t3_b");

    let run_exports = |ws: &PathBuf| -> Vec<(&'static str, String)> {
        let mut engine =
            PixelEngine::new(PixelConfig::default(), vec![ws.clone()]).expect("engine");
        create_multiframe_tagged_doc(&mut engine, "det");

        let cases: &[(&str, Value)] = &[
            (
                "exports/det.opix",
                json!({ "actor": "human", "doc_id": "det", "preset": "opix", "format": "opix", "path": "exports/det.opix" }),
            ),
            (
                "exports/det.png",
                json!({ "actor": "human", "doc_id": "det", "preset": "sprite_sheet", "format": "png", "tag": "walk", "path": "exports/det.png" }),
            ),
            (
                "exports/det.gif",
                json!({ "actor": "human", "doc_id": "det", "preset": "sprite_sheet", "format": "gif", "tag": "walk", "path": "exports/det.gif" }),
            ),
            (
                "exports/det.json",
                json!({ "actor": "human", "doc_id": "det", "preset": "sprite_sheet", "format": "json", "tag": "walk", "path": "exports/det.json" }),
            ),
            (
                "exports/det.aseprite",
                json!({ "actor": "human", "doc_id": "det", "preset": "aseprite", "format": "aseprite", "path": "exports/det.aseprite" }),
            ),
        ];
        let mut hashes = Vec::new();
        for (idx, (rel, args)) in cases.iter().enumerate() {
            engine
                .dispatch_command(
                    "pixel.export_workspace",
                    &map_from(args.clone()),
                    3_000 + idx as u64,
                )
                .expect("deterministic export");
            let bytes = fs::read(ws.join(rel)).expect("read exported file");
            hashes.push((*rel, blake3::hash(&bytes).to_hex().to_string()));
        }
        hashes
    };

    let hashes_a = run_exports(&ws_a);
    let hashes_b = run_exports(&ws_b);
    assert_eq!(hashes_a, hashes_b, "all exports must be bit-identical");

    let _ = fs::remove_dir_all(&ws_a);
    let _ = fs::remove_dir_all(&ws_b);
}

#[cfg(unix)]
#[test]
fn tier4_fuzz_adversarial_export_paths_and_symlinks_fail_closed() {
    use std::os::unix::fs::symlink;

    let ws = temp_ws("t4_ws");
    let outside = temp_ws("t4_outside");
    symlink(&outside, ws.join("exports")).expect("symlink exports -> outside");
    fs::create_dir_all(ws.join("real")).expect("create real dir");
    symlink(&outside, ws.join("real/nested")).expect("symlink real/nested -> outside");

    let mut engine = PixelEngine::new(PixelConfig::default(), vec![ws.clone()]).expect("engine");
    create_multiframe_tagged_doc(&mut engine, "fuzz");

    let malicious_paths = [
        "exports/escape.png",
        "exports/deep/escape.opix",
        "real/nested/escape.gif",
        "real/nested/escape.json",
        "../escape.png",
        "safe/../../escape.aseprite",
        "bad\0name.png",
        "/etc/passwd",
        "",
    ];

    for (i, bad_path) in malicious_paths.iter().enumerate() {
        for fmt in ["opix", "png", "gif", "json", "aseprite"] {
            let err = engine
                .dispatch_command(
                    "pixel.export_workspace",
                    &map_from(json!({
                        "actor": "human",
                        "doc_id": "fuzz",
                        "format": fmt,
                        "path": bad_path
                    })),
                    4_000 + (i * 10) as u64,
                )
                .expect_err("malicious export path must fail closed");
            assert!(
                matches!(err.code(), "PATH_REJECTED" | "INVALID_PARAMS"),
                "unexpected error for ({fmt}, {bad_path:?}): {err:?}"
            );
        }
    }

    assert!(
        fs::read_dir(&outside).unwrap().next().is_none(),
        "zero files may ever be created outside confined workspace root"
    );

    let _ = fs::remove_dir_all(&ws);
    let _ = fs::remove_dir_all(&outside);
}
