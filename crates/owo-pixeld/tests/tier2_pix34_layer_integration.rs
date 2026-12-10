//! Tier 2 integration and Tier 4 fuzz tests for issue #34 in `owo-pixeld`:
//! `pixel.layer_mutate` (`reorder`, `set_blend_mode`, `rename`, `remove` invariants),
//! `pixel.layer_list` (`blend_mode`), and MCP parity schema checks.

use std::collections::BTreeSet;

use owo_pixeld::cli::parse_cli_invocation;
use owo_pixeld::config::PixelConfig;
use owo_pixeld::engine::PixelEngine;
use owo_pixeld::parity;
use serde_json::{Map, Value, json};

fn make_engine() -> PixelEngine {
    PixelEngine::new(PixelConfig::default(), Vec::new()).expect("engine")
}

fn call(engine: &mut PixelEngine, method: &str, params: Value) -> Result<Value, String> {
    let map: Map<String, Value> = params
        .as_object()
        .cloned()
        .expect("params must be a JSON object");
    engine
        .dispatch_command(method, &map, 1_000)
        .map(|(val, _notifs)| val)
        .map_err(|e| format!("{}: {e}", e.code()))
}

#[test]
fn layer_list_returns_blend_mode_and_layer_mutate_supports_all_ops() {
    let mut engine = make_engine();
    call(
        &mut engine,
        "pixel.doc_create",
        json!({ "doc_id": "d1", "width": 16, "height": 16, "color_mode": "rgba32", "actor": "human" }),
    )
    .expect("doc_new");

    // Add second layer
    call(
        &mut engine,
        "pixel.layer_mutate",
        json!({ "doc_id": "d1", "actor": "human", "op": "add", "name": "Top" }),
    )
    .expect("add layer");

    let list = call(&mut engine, "pixel.layer_list", json!({ "doc_id": "d1" })).expect("list");
    let layers = list["layers"].as_array().expect("layers array");
    assert_eq!(layers.len(), 2);
    assert_eq!(layers[0]["id"], 1);
    assert_eq!(layers[0]["blend_mode"], "normal");
    assert_eq!(layers[1]["id"], 2);
    assert_eq!(layers[1]["name"], "Top");
    assert_eq!(layers[1]["blend_mode"], "normal");

    // Set all 6 blend modes on layer 2
    for mode in ["normal", "multiply", "screen", "overlay", "add", "subtract"] {
        call(
            &mut engine,
            "pixel.layer_mutate",
            json!({ "doc_id": "d1", "actor": "human", "op": "set_blend_mode", "layer_id": 2, "blend_mode": mode }),
        )
        .expect("set_blend_mode");
        let l = call(&mut engine, "pixel.layer_list", json!({ "doc_id": "d1" })).expect("list");
        assert_eq!(l["layers"][1]["blend_mode"], mode);
    }

    // Invalid blend mode rejected fail-closed
    let bad_mode = call(
        &mut engine,
        "pixel.layer_mutate",
        json!({ "doc_id": "d1", "actor": "human", "op": "set_blend_mode", "layer_id": 2, "blend_mode": "color_dodge" }),
    );
    assert!(bad_mode.is_err());

    // Reorder layer 2 to index 0
    call(
        &mut engine,
        "pixel.layer_mutate",
        json!({ "doc_id": "d1", "actor": "human", "op": "reorder", "layer_id": 2, "index": 0 }),
    )
    .expect("reorder");
    let after_reorder =
        call(&mut engine, "pixel.layer_list", json!({ "doc_id": "d1" })).expect("list");
    assert_eq!(after_reorder["layers"][0]["id"], 2);
    assert_eq!(after_reorder["layers"][1]["id"], 1);

    // Rename layer 2
    call(
        &mut engine,
        "pixel.layer_mutate",
        json!({ "doc_id": "d1", "actor": "human", "op": "rename", "layer_id": 2, "name": "Highlights" }),
    )
    .expect("rename");
    let after_rename =
        call(&mut engine, "pixel.layer_list", json!({ "doc_id": "d1" })).expect("list");
    assert_eq!(after_rename["layers"][0]["name"], "Highlights");

    // Lock layer 2 -> rename and remove both fail
    call(
        &mut engine,
        "pixel.layer_mutate",
        json!({ "doc_id": "d1", "actor": "human", "op": "set_locked", "layer_id": 2, "locked": true }),
    )
    .expect("lock");
    assert!(
        call(
            &mut engine,
            "pixel.layer_mutate",
            json!({ "doc_id": "d1", "actor": "human", "op": "rename", "layer_id": 2, "name": "Nope" }),
        )
        .is_err()
    );
    assert!(
        call(
            &mut engine,
            "pixel.layer_mutate",
            json!({ "doc_id": "d1", "actor": "human", "op": "remove", "layer_id": 2 }),
        )
        .is_err()
    );

    // Unlock and remove layer 2 -> succeeds, then removing last layer 1 fails
    call(
        &mut engine,
        "pixel.layer_mutate",
        json!({ "doc_id": "d1", "actor": "human", "op": "set_locked", "layer_id": 2, "locked": false }),
    )
    .expect("unlock");
    call(
        &mut engine,
        "pixel.layer_mutate",
        json!({ "doc_id": "d1", "actor": "human", "op": "remove", "layer_id": 2 }),
    )
    .expect("remove layer 2");
    assert!(
        call(
            &mut engine,
            "pixel.layer_mutate",
            json!({ "doc_id": "d1", "actor": "human", "op": "remove", "layer_id": 1 }),
        )
        .is_err()
    );
}

#[test]
fn parity_schema_exposes_layer_op_extensions() {
    parity::verify_parity_invariants().expect("parity invariants");
    let spec = parity::PARITY_TOOLS
        .iter()
        .find(|s| s.id == "layer_op")
        .expect("layer_op parity spec");
    let schema = spec.input_schema();
    let ops = schema["properties"]["op"]["enum"]
        .as_array()
        .expect("op enum");
    let op_strs: BTreeSet<&str> = ops.iter().filter_map(Value::as_str).collect();
    for required in [
        "add",
        "remove",
        "reorder",
        "set_visible",
        "set_locked",
        "set_opacity",
        "set_blend_mode",
        "rename",
    ] {
        assert!(op_strs.contains(required), "missing op '{required}'");
    }
    let blend_enum: BTreeSet<&str> = schema["properties"]["blend_mode"]["enum"]
        .as_array()
        .expect("blend_mode enum")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(blend_enum.len(), 6);
    assert!(schema["properties"].get("index").is_some());
    assert!(schema["properties"].get("parent_id").is_some());

    // Verify CLI flag parser accepts --blend-mode and --parent-id for 1:1 CLI/MCP parity
    let cli_blend = parse_cli_invocation(&[
        "layer-op".into(),
        "--doc-id".into(),
        "d1".into(),
        "--op".into(),
        "set_blend_mode".into(),
        "--layer-id".into(),
        "2".into(),
        "--blend-mode".into(),
        "multiply".into(),
    ])
    .expect("cli parse --blend-mode");
    assert_eq!(cli_blend.ctl_command, "pixel.layer_mutate");
    assert_eq!(cli_blend.arguments["blend_mode"], "multiply");

    let cli_reorder = parse_cli_invocation(&[
        "layer-op".into(),
        "--doc-id".into(),
        "d1".into(),
        "--op".into(),
        "reorder".into(),
        "--layer-id".into(),
        "2".into(),
        "--parent-id".into(),
        "1".into(),
        "--index".into(),
        "0".into(),
    ])
    .expect("cli parse --parent-id");
    assert_eq!(cli_reorder.arguments["parent_id"], 1);
    assert_eq!(cli_reorder.arguments["index"], 0);
}

#[test]
fn tier4_fuzz_layer_lifecycle_invariants() {
    let mut engine = make_engine();
    call(
        &mut engine,
        "pixel.doc_create",
        json!({ "doc_id": "fuzz", "width": 16, "height": 16, "color_mode": "rgba32", "actor": "human" }),
    )
    .expect("doc_new");

    let blend_modes = ["normal", "multiply", "screen", "overlay", "add", "subtract"];
    let mut seed: u64 = 0xDEAD_BEEF_CAFE_0034;
    let mut next_u64 = || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        seed
    };

    let mut ever_seen_ids = BTreeSet::new();
    ever_seen_ids.insert(1u64);

    for step in 0..250u32 {
        let list =
            call(&mut engine, "pixel.layer_list", json!({ "doc_id": "fuzz" })).expect("list");
        let layers = list["layers"].as_array().expect("layers");
        assert!(!layers.is_empty(), "step {step}: must never have 0 layers");

        // Verify unique IDs in live list
        let live_ids: BTreeSet<u64> = layers.iter().filter_map(|l| l["id"].as_u64()).collect();
        assert_eq!(
            live_ids.len(),
            layers.len(),
            "step {step}: duplicate layer IDs"
        );

        let pick = &layers[(next_u64() as usize) % layers.len()];
        let lid = pick["id"].as_u64().expect("id");
        let is_locked = pick["locked"].as_bool().expect("locked");

        match next_u64() % 10 {
            0 => {
                if layers.len() < 12 {
                    let res = call(
                        &mut engine,
                        "pixel.layer_mutate",
                        json!({ "doc_id": "fuzz", "actor": "human", "op": "add", "name": format!("L{step}") }),
                    );
                    assert!(res.is_ok());
                    let after = call(&mut engine, "pixel.layer_list", json!({ "doc_id": "fuzz" }))
                        .expect("list");
                    let new_id = after["layers"]
                        .as_array()
                        .expect("layers array")
                        .last()
                        .expect("non-empty layers")["id"]
                        .as_u64()
                        .expect("layer id");
                    assert!(
                        ever_seen_ids.insert(new_id),
                        "step {step}: layer ID collision {new_id}"
                    );
                }
            }
            1 => {
                let res = call(
                    &mut engine,
                    "pixel.layer_mutate",
                    json!({ "doc_id": "fuzz", "actor": "human", "op": "remove", "layer_id": lid }),
                );
                if is_locked || layers.len() == 1 {
                    assert!(
                        res.is_err(),
                        "step {step}: remove must fail when locked or last"
                    );
                } else {
                    assert!(
                        res.is_ok(),
                        "step {step}: remove unlocked non-last should succeed"
                    );
                }
            }
            2 => {
                let target_idx = (next_u64() as usize) % layers.len();
                let res = call(
                    &mut engine,
                    "pixel.layer_mutate",
                    json!({ "doc_id": "fuzz", "actor": "human", "op": "reorder", "layer_id": lid, "index": target_idx }),
                );
                assert!(res.is_ok(), "step {step}: valid reorder failed: {res:?}");
            }
            3 => {
                let res = call(
                    &mut engine,
                    "pixel.layer_mutate",
                    json!({ "doc_id": "fuzz", "actor": "human", "op": "rename", "layer_id": lid, "name": format!("Name_{step}") }),
                );
                if is_locked {
                    assert!(res.is_err(), "step {step}: rename locked must fail");
                } else {
                    assert!(res.is_ok(), "step {step}: rename unlocked should succeed");
                }
            }
            4 => {
                let _ = call(
                    &mut engine,
                    "pixel.layer_mutate",
                    json!({ "doc_id": "fuzz", "actor": "human", "op": "set_locked", "layer_id": lid, "locked": !is_locked }),
                );
            }
            5 => {
                let vis = pick["visible"].as_bool().expect("visible bool");
                let _ = call(
                    &mut engine,
                    "pixel.layer_mutate",
                    json!({ "doc_id": "fuzz", "actor": "human", "op": "set_visible", "layer_id": lid, "visible": !vis }),
                );
            }
            6 => {
                let opq = (next_u64() % 256) as u8;
                let _ = call(
                    &mut engine,
                    "pixel.layer_mutate",
                    json!({ "doc_id": "fuzz", "actor": "human", "op": "set_opacity", "layer_id": lid, "opacity": opq }),
                );
            }
            7 => {
                let bm = blend_modes[(next_u64() as usize) % blend_modes.len()];
                let res = call(
                    &mut engine,
                    "pixel.layer_mutate",
                    json!({ "doc_id": "fuzz", "actor": "human", "op": "set_blend_mode", "layer_id": lid, "blend_mode": bm }),
                );
                assert!(res.is_ok());
            }
            8 => {
                let x = (next_u64() % 16) as i32;
                let y = (next_u64() % 16) as i32;
                let res = call(
                    &mut engine,
                    "pixel.paint_batch",
                    json!({
                        "doc_id": "fuzz",
                        "actor": "human",
                        "layer_id": lid,
                        "frame_id": 1,
                        "edits": [{ "x": x, "y": y, "rgba": [255, 128, 64, 255] }]
                    }),
                );
                if is_locked {
                    assert!(res.is_err(), "step {step}: paint on locked layer must fail");
                } else {
                    assert!(
                        res.is_ok(),
                        "step {step}: paint on unlocked layer should succeed"
                    );
                }
            }
            _ => {
                let method = if next_u64() % 2 == 0 {
                    "pixel.undo"
                } else {
                    "pixel.redo"
                };
                let _ = call(
                    &mut engine,
                    method,
                    json!({ "doc_id": "fuzz", "actor": "human" }),
                );
            }
        }
    }
}
