//! 4-Tier Verification Suite (`RULE-030`) for Issue #45:
//! 100% agent-user action parity across daemon (`owo-pixeld`), CLI (`owo pixel`), and MCP (`owo_pixel_*`),
//! while strictly preserving human-only Takeover Lock & Pillar 5 approval boundaries.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::thread;

use owo_pixeld::abilities::pixel_ability_manifest;
use owo_pixeld::cli::{execute_cli, parse_cli_invocation};
use owo_pixeld::config::PixelConfig;
use owo_pixeld::control::{DaemonOptions, DaemonServer};
use owo_pixeld::engine::{MAX_OPEN_DOCUMENTS, PixelEngine, TranscriptStep};
use owo_pixeld::mcp::McpServer;
use owo_pixeld::parity::{
    PARITY_TOOLS, ToolTier, find_by_cli_subcommand, find_by_ctl_command, find_by_mcp_name,
    verify_parity_invariants,
};
use owo_pixeld::policy::{ApprovalRequirements, McpPolicy};
use serde_json::{Map, Value, json};

fn temp_test_dir(tag: &str) -> PathBuf {
    let base = if std::path::Path::new("/Volumes/Tabletop/.tmp").is_dir() {
        PathBuf::from("/Volumes/Tabletop/.tmp")
    } else {
        std::env::temp_dir()
    };
    let dir = base.join(format!(
        "owo-pixel-pix45-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn map_from(val: Value) -> Map<String, Value> {
    match val {
        Value::Object(m) => m,
        _ => panic!("expected JSON object"),
    }
}

fn cli_args(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

fn mcp_call(mcp: &McpServer, id: u64, name: &str, arguments: Value) -> Value {
    let req = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {
            "name": name,
            "arguments": arguments,
        }
    });
    mcp.handle_value(req).expect("tools/call response")
}

fn decode_base64_std(input: &str) -> Vec<u8> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes = input.as_bytes();
    assert_eq!(bytes.len() % 4, 0, "base64 length must be multiple of 4");
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    let (chunks, _) = bytes.as_chunks::<4>();
    for chunk in chunks {
        let a = val(chunk[0]).expect("valid b64 char 0");
        let b = val(chunk[1]).expect("valid b64 char 1");
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2]).expect("valid b64 char 2");
            out.push((b << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val(chunk[3]).expect("valid b64 char 3");
                out.push((c << 6) | d);
            }
        }
    }
    out
}

fn start_daemon(
    root: &std::path::Path,
) -> (
    PathBuf,
    std::sync::Arc<owo_pixeld::control::DaemonState>,
    thread::JoinHandle<()>,
) {
    let state_dir = root.join("state");
    let sock_path = root.join("control.sock");
    let workspace = root.join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");

    let opts = DaemonOptions {
        config: PixelConfig::default(),
        config_path: None,
        state_dir,
        control_socket_path: sock_path.clone(),
        owod_socket_path: None,
        allowed_roots_override: Some(vec![workspace]),
        approval_requirements: ApprovalRequirements::default(),
    };
    let server = DaemonServer::bind(opts).expect("bind daemon");
    let state = server.state();
    let handle = thread::spawn(move || {
        let _ = server.serve();
    });
    (sock_path, state, handle)
}

// ============================================================================
// Tier 1 (Unit): Parity Table, Ability Manifest Schemas, Enum Alignment, CLI
// ============================================================================

#[test]
fn tier1_parity_table_covers_all_agent_tools_and_excludes_human_only_controls() {
    verify_parity_invariants().expect("parity invariants must hold");

    let required_read_only = [
        "inspect",
        "doc_list",
        "read_region",
        "list_presets",
        "render_preview",
        "layer_list",
        "palette_get",
        "history_list",
        "lock_status",
        "approval_list",
    ];
    let required_write = [
        "new",
        "open",
        "save",
        "resize",
        "close",
        "set_wrap",
        "draw",
        "draw_tool",
        "cel_op",
        "transform_cel",
        "selection_op",
        "layer_op",
        "timeline_op",
        "palette_op",
        "procgen",
        "undo_redo",
        "export",
    ];
    let required_prompt = [
        "baseline_overwrite",
        "export_outside_workspace",
        "config_write",
    ];

    assert_eq!(
        PARITY_TOOLS.len(),
        required_read_only.len() + required_write.len() + required_prompt.len()
    );

    for id in required_read_only {
        let spec = find_by_mcp_name(&format!("owo_pixel_{id}")).expect("read-only tool registered");
        assert_eq!(spec.tier, ToolTier::ReadOnly);
        assert_eq!(
            find_by_cli_subcommand(spec.cli_subcommand).map(|s| s.id),
            Some(id)
        );
        assert_eq!(
            find_by_ctl_command(spec.ctl_command).map(|s| s.id),
            Some(id)
        );
    }
    for id in required_write {
        let spec = find_by_mcp_name(&format!("owo_pixel_{id}")).expect("write tool registered");
        assert_eq!(spec.tier, ToolTier::WorkspaceWrite);
        assert_eq!(
            find_by_cli_subcommand(spec.cli_subcommand).map(|s| s.id),
            Some(id)
        );
        assert_eq!(
            find_by_ctl_command(spec.ctl_command).map(|s| s.id),
            Some(id)
        );
    }

    // Human-only security controls MUST remain excluded from MCP parity table.
    for forbidden in [
        "owo_pixel_lock_engage",
        "owo_pixel_lock_release",
        "owo_pixel_approval_confirm",
        "owo_pixel_approval_deny",
    ] {
        assert!(
            find_by_mcp_name(forbidden).is_none(),
            "human-only control {forbidden} must NEVER be in PARITY_TOOLS"
        );
    }

    // Timeline direction schema accepts both canonical `ping_pong` and legacy `pingpong`.
    let tl_schema = find_by_mcp_name("owo_pixel_timeline_op")
        .expect("timeline_op")
        .input_schema();
    let dirs = tl_schema["properties"]["direction"]["enum"]
        .as_array()
        .expect("direction enum");
    assert!(dirs.contains(&json!("ping_pong")));
    assert!(dirs.contains(&json!("pingpong")));
}

#[test]
fn tier1_ability_manifest_has_non_empty_output_schemas_and_additional_properties_false() {
    let manifest = pixel_ability_manifest();
    let mut seen = std::collections::BTreeSet::new();
    for cmd in &manifest.commands {
        assert!(
            seen.insert(cmd.name.clone()),
            "duplicate command in ability manifest: {}",
            cmd.name
        );
        assert_eq!(
            cmd.input_schema
                .get("additionalProperties")
                .and_then(Value::as_bool),
            Some(false),
            "command {} input_schema must set additionalProperties=false",
            cmd.name
        );
        assert_eq!(
            cmd.output_schema.get("type").and_then(Value::as_str),
            Some("object"),
            "command {} output_schema must have type=object",
            cmd.name
        );
        let out_props = cmd
            .output_schema
            .get("properties")
            .and_then(Value::as_object)
            .expect("output_schema.properties");
        assert!(
            !out_props.is_empty(),
            "command {} output_schema.properties must be non-empty",
            cmd.name
        );
    }
}

#[test]
fn tier1_cli_parses_all_new_parity_subcommands() {
    let cases: &[&[&str]] = &[
        &["doc-list"],
        &["layer-list", "--doc-id", "d1"],
        &["palette-get", "--doc-id", "d1"],
        &["history-list", "--doc-id", "d1"],
        &["lock-status"],
        &["approval-list"],
        &["open", "--path", "/tmp/a.opix"],
        &["save", "--doc-id", "d1", "--path", "/tmp/a.opix"],
        &[
            "resize",
            "--doc-id",
            "d1",
            "--width",
            "16",
            "--height",
            "16",
            "--preserve-pixels",
            "true",
        ],
        &["close", "--doc-id", "d1"],
        &[
            "set-wrap", "--doc-id", "d1", "--wrap-x", "true", "--wrap-y", "false",
        ],
        &[
            "draw-tool",
            "--doc-id",
            "d1",
            "--op",
            "line",
            "--x0",
            "0",
            "--y0",
            "0",
            "--x1",
            "7",
            "--y1",
            "7",
            "--rgba",
            "255,0,0,255",
        ],
        &[
            "cel-op",
            "--doc-id",
            "d1",
            "--op",
            "trim",
            "--layer-id",
            "1",
            "--frame-id",
            "1",
        ],
        &[
            "transform-cel",
            "--doc-id",
            "d1",
            "--op",
            "flip",
            "--axis",
            "horizontal",
        ],
    ];
    for argv in cases {
        let inv = parse_cli_invocation(&cli_args(argv))
            .unwrap_or_else(|e| panic!("failed parsing {:?}: {e}", argv));
        assert!(inv.parity_id.is_some(), "expected parity_id for {:?}", argv);
    }
}

// ============================================================================
// Tier 2 (Integration): Full End-to-End Daemon + CLI + MCP Round-Trip
// ============================================================================

#[test]
fn tier2_end_to_end_daemon_cli_mcp_parity_and_security_boundaries() {
    let dir = temp_test_dir("tier2");
    let workspace = dir.join("workspace");
    let (sock, state, handle) = start_daemon(&dir);
    let mcp = McpServer::new(sock.clone(), McpPolicy::default_open(), None);

    // 1. Verify MCP tools/list exposes all 5 P0 read-only tools + new lifecycle/drawing tools,
    //    and excludes human-only controls.
    let list_resp = mcp
        .handle_value(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }))
        .expect("tools/list");
    let tools = list_resp["result"]["tools"]
        .as_array()
        .expect("tools array");
    let tool_names: std::collections::BTreeSet<&str> =
        tools.iter().filter_map(|t| t["name"].as_str()).collect();
    for expected in [
        "owo_pixel_doc_list",
        "owo_pixel_layer_list",
        "owo_pixel_palette_get",
        "owo_pixel_history_list",
        "owo_pixel_lock_status",
        "owo_pixel_approval_list",
        "owo_pixel_open",
        "owo_pixel_save",
        "owo_pixel_resize",
        "owo_pixel_close",
        "owo_pixel_set_wrap",
        "owo_pixel_draw_tool",
        "owo_pixel_cel_op",
        "owo_pixel_transform_cel",
    ] {
        assert!(tool_names.contains(expected), "missing MCP tool {expected}");
    }
    for forbidden in [
        "owo_pixel_lock_engage",
        "owo_pixel_lock_release",
        "owo_pixel_approval_confirm",
        "owo_pixel_approval_deny",
    ] {
        assert!(
            !tool_names.contains(forbidden),
            "forbidden MCP tool {forbidden}"
        );
        let err = mcp_call(&mcp, 2, forbidden, json!({}));
        assert_eq!(err["result"]["isError"], json!(true));
        assert_eq!(
            err["result"]["structuredContent"]["code"],
            json!("UNKNOWN_TOOL")
        );
    }

    // 2. Create 8x8 RGBA document via MCP and list it.
    let created = mcp_call(
        &mcp,
        10,
        "owo_pixel_new",
        json!({ "doc_id": "hero", "width": 8, "height": 8, "color_mode": "rgba32" }),
    );
    assert_eq!(created["result"]["isError"], json!(false), "{created}");

    let listed = mcp_call(&mcp, 11, "owo_pixel_doc_list", json!({}));
    assert_eq!(listed["result"]["isError"], json!(false));
    assert_eq!(listed["result"]["structuredContent"]["count"], json!(1));

    // 3. Draw primitives: pencil, line, rect, ellipse, flood_fill, eraser + set_wrap.
    let wrap_res = mcp_call(
        &mcp,
        12,
        "owo_pixel_set_wrap",
        json!({ "doc_id": "hero", "wrap_x": true, "wrap_y": true }),
    );
    assert_eq!(wrap_res["result"]["isError"], json!(false), "{wrap_res}");

    for (id, op_args) in [
        (
            13,
            json!({ "doc_id": "hero", "op": "pencil", "points": [[0, 0], [1, 0], [2, 0]], "pixel_perfect": true, "rgba": [255, 0, 0, 255] }),
        ),
        (
            14,
            json!({ "doc_id": "hero", "op": "line", "x0": 0, "y0": 1, "x1": 7, "y1": 1, "rgba": [0, 255, 0, 255] }),
        ),
        (
            15,
            json!({ "doc_id": "hero", "op": "rect", "x0": 2, "y0": 2, "x1": 5, "y1": 5, "shape_mode": "outline", "rgba": [0, 0, 255, 255] }),
        ),
        (
            16,
            json!({ "doc_id": "hero", "op": "ellipse", "x0": 1, "y0": 2, "x1": 6, "y1": 7, "shape_mode": "filled", "rgba": [200, 168, 107, 255] }),
        ),
        (
            17,
            json!({ "doc_id": "hero", "op": "flood_fill", "x": 7, "y": 7, "connectivity": 4, "tolerance": 0, "rgba": [40, 50, 60, 255] }),
        ),
        (
            18,
            json!({ "doc_id": "hero", "op": "eraser", "points": [[0, 0]] }),
        ),
    ] {
        let r = mcp_call(&mcp, id, "owo_pixel_draw_tool", op_args);
        assert_eq!(r["result"]["isError"], json!(false), "draw_tool {id}: {r}");
    }

    // 4. Cel transforms: flip, rotate90, tile_offset.
    for (id, t_args) in [
        (
            20,
            json!({ "doc_id": "hero", "op": "flip", "axis": "horizontal" }),
        ),
        (
            21,
            json!({ "doc_id": "hero", "op": "rotate90", "rotation": "cw90" }),
        ),
        (
            22,
            json!({ "doc_id": "hero", "op": "tile_offset", "dx": 2, "dy": -1 }),
        ),
    ] {
        let r = mcp_call(&mcp, id, "owo_pixel_transform_cel", t_args);
        assert_eq!(
            r["result"]["isError"],
            json!(false),
            "transform_cel {id}: {r}"
        );
    }

    // 5. Group layer + nested child layer + reorder + blend mode + layer_list.
    let grp = mcp_call(
        &mcp,
        23,
        "owo_pixel_layer_op",
        json!({ "doc_id": "hero", "op": "add", "name": "Props", "kind": "group" }),
    );
    assert_eq!(grp["result"]["isError"], json!(false), "{grp}");
    let grp_id = grp["result"]["structuredContent"]["layer_id"]
        .as_u64()
        .expect("group layer_id");

    let child = mcp_call(
        &mcp,
        24,
        "owo_pixel_layer_op",
        json!({ "doc_id": "hero", "op": "add", "name": "Sword", "kind": "image", "parent_id": grp_id }),
    );
    assert_eq!(child["result"]["isError"], json!(false), "{child}");
    let child_id = child["result"]["structuredContent"]["layer_id"]
        .as_u64()
        .expect("child layer_id");

    let layers = mcp_call(
        &mcp,
        25,
        "owo_pixel_layer_list",
        json!({ "doc_id": "hero" }),
    );
    assert_eq!(layers["result"]["isError"], json!(false));
    let layer_arr = layers["result"]["structuredContent"]["layers"]
        .as_array()
        .expect("layers");
    assert!(
        layer_arr
            .iter()
            .any(|l| l["id"] == json!(grp_id) && l["kind"] == json!("group")),
        "group layer missing from layer_list: {layer_arr:?}"
    );
    assert!(
        layer_arr
            .iter()
            .any(|l| l["id"] == json!(child_id) && l["parent_id"] == json!(grp_id)),
        "child layer missing parent_id in layer_list: {layer_arr:?}"
    );

    // 6. Timeline ops: insert, duplicate, reorder, add_tag with `ping_pong`.
    let f_ins = mcp_call(
        &mcp,
        26,
        "owo_pixel_timeline_op",
        json!({ "doc_id": "hero", "op": "insert", "index": 1, "duration_ms": 120 }),
    );
    assert_eq!(f_ins["result"]["isError"], json!(false), "{f_ins}");
    let f_dup = mcp_call(
        &mcp,
        27,
        "owo_pixel_timeline_op",
        json!({ "doc_id": "hero", "op": "duplicate", "index": 0 }),
    );
    assert_eq!(f_dup["result"]["isError"], json!(false), "{f_dup}");
    let f_reord = mcp_call(
        &mcp,
        28,
        "owo_pixel_timeline_op",
        json!({ "doc_id": "hero", "op": "reorder", "from_index": 0, "to_index": 2 }),
    );
    assert_eq!(f_reord["result"]["isError"], json!(false), "{f_reord}");
    let tag_pp = mcp_call(
        &mcp,
        29,
        "owo_pixel_timeline_op",
        json!({ "doc_id": "hero", "op": "add_tag", "name": "walk", "from_frame": 0, "to_frame": 2, "direction": "ping_pong" }),
    );
    assert_eq!(tag_pp["result"]["isError"], json!(false), "{tag_pp}");

    // 7. Cel ops: put, set_opacity, trim, link, unlink, remove.
    let cel_put = mcp_call(
        &mcp,
        30,
        "owo_pixel_cel_op",
        json!({
            "doc_id": "hero",
            "op": "put",
            "layer_id": child_id,
            "frame_id": 1,
            "x": 1,
            "y": 1,
            "w": 2,
            "h": 2,
            "pixels": [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255, 255, 255, 255]]
        }),
    );
    assert_eq!(cel_put["result"]["isError"], json!(false), "{cel_put}");
    for (id, c_args, expected_fid) in [
        (
            31,
            json!({ "doc_id": "hero", "op": "set_opacity", "layer_id": child_id, "frame_id": 1, "opacity": 200 }),
            1u64,
        ),
        (
            32,
            json!({ "doc_id": "hero", "op": "trim", "layer_id": child_id, "frame_id": 1 }),
            1u64,
        ),
        (
            33,
            json!({ "doc_id": "hero", "op": "link", "layer_id": child_id, "src_frame_id": 1, "dst_frame_id": 2 }),
            2u64,
        ),
        (
            34,
            json!({ "doc_id": "hero", "op": "unlink", "layer_id": child_id, "frame_id": 2 }),
            2u64,
        ),
        (
            35,
            json!({ "doc_id": "hero", "op": "remove", "layer_id": child_id, "frame_id": 2 }),
            2u64,
        ),
    ] {
        let r = mcp_call(&mcp, id, "owo_pixel_cel_op", c_args);
        assert_eq!(r["result"]["isError"], json!(false), "cel_op {id}: {r}");
        assert_eq!(
            r["result"]["structuredContent"]["frame_id"],
            json!(expected_fid)
        );
    }

    // 7b. Frame duplicate succeeds even when a layer is locked (skips locked layer cel).
    let lock_child = mcp_call(
        &mcp,
        351,
        "owo_pixel_layer_op",
        json!({ "doc_id": "hero", "op": "set_locked", "layer_id": child_id, "locked": true }),
    );
    assert_eq!(
        lock_child["result"]["isError"],
        json!(false),
        "{lock_child}"
    );
    let dup_locked = mcp_call(
        &mcp,
        352,
        "owo_pixel_timeline_op",
        json!({ "doc_id": "hero", "op": "duplicate", "index": 0 }),
    );
    assert_eq!(
        dup_locked["result"]["isError"],
        json!(false),
        "{dup_locked}"
    );
    let unlock_child = mcp_call(
        &mcp,
        353,
        "owo_pixel_layer_op",
        json!({ "doc_id": "hero", "op": "set_locked", "layer_id": child_id, "locked": false }),
    );
    assert_eq!(
        unlock_child["result"]["isError"],
        json!(false),
        "{unlock_child}"
    );

    // 8. Bulk palette ops: set_palette on RGBA + swap/remap/quantize on Indexed8 + palette_get.
    let p_set_rgba = mcp_call(
        &mcp,
        36,
        "owo_pixel_palette_op",
        json!({
            "doc_id": "hero",
            "op": "set_palette",
            "entries": [[0,0,0,0], [255,0,0,255], [0,255,0,255], [0,0,255,255]]
        }),
    );
    assert_eq!(
        p_set_rgba["result"]["isError"],
        json!(false),
        "{p_set_rgba}"
    );

    let idx_doc = mcp_call(
        &mcp,
        360,
        "owo_pixel_new",
        json!({ "doc_id": "idx_hero", "width": 8, "height": 8, "color_mode": "indexed8" }),
    );
    assert_eq!(idx_doc["result"]["isError"], json!(false), "{idx_doc}");
    let p_set_idx = mcp_call(
        &mcp,
        361,
        "owo_pixel_palette_op",
        json!({
            "doc_id": "idx_hero",
            "op": "set_palette",
            "entries": [[0,0,0,0], [255,0,0,255], [0,255,0,255], [0,0,255,255]]
        }),
    );
    assert_eq!(p_set_idx["result"]["isError"], json!(false), "{p_set_idx}");
    let p_swap = mcp_call(
        &mcp,
        37,
        "owo_pixel_palette_op",
        json!({ "doc_id": "idx_hero", "op": "swap", "index_a": 1, "index_b": 2, "remap_pixels": true }),
    );
    assert_eq!(p_swap["result"]["isError"], json!(false), "{p_swap}");
    let p_remap = mcp_call(
        &mcp,
        38,
        "owo_pixel_palette_op",
        json!({ "doc_id": "idx_hero", "op": "remap", "mapping": [0, 2, 1, 3] }),
    );
    assert_eq!(p_remap["result"]["isError"], json!(false), "{p_remap}");
    let p_quant = mcp_call(
        &mcp,
        39,
        "owo_pixel_palette_op",
        json!({
            "doc_id": "idx_hero",
            "op": "quantize",
            "entries": [[0,0,0,0], [200,168,107,255], [255,255,255,255]],
            "dither": "bayer4x4"
        }),
    );
    assert_eq!(p_quant["result"]["isError"], json!(false), "{p_quant}");

    let p_get = mcp_call(
        &mcp,
        40,
        "owo_pixel_palette_get",
        json!({ "doc_id": "idx_hero" }),
    );
    assert_eq!(p_get["result"]["isError"], json!(false));
    assert_eq!(
        p_get["result"]["structuredContent"]["entries"]
            .as_array()
            .map(Vec::len),
        Some(3)
    );
    let _ = mcp_call(
        &mcp,
        401,
        "owo_pixel_close",
        json!({ "doc_id": "idx_hero" }),
    );

    // 8b. Anti-spoofing negative security check: MCP caller cannot claim actor="human".
    let spoof = mcp_call(
        &mcp,
        402,
        "owo_pixel_set_wrap",
        json!({ "doc_id": "hero", "wrap_x": false, "wrap_y": false, "actor": "human" }),
    );
    assert_eq!(spoof["result"]["isError"], json!(true));
    assert_eq!(
        spoof["result"]["structuredContent"]["code"],
        json!("POLICY_DENIED")
    );

    // 9. Procgen with custom palette override.
    let pg = mcp_call(
        &mcp,
        41,
        "owo_pixel_procgen",
        json!({
            "doc_id": "hero",
            "preset": "rock",
            "seed": 42,
            "dither": "bayer4x4",
            "palette": [[16,16,24,255], [100,100,120,255], [200,200,220,255]]
        }),
    );
    assert_eq!(pg["result"]["isError"], json!(false), "{pg}");

    // 10. Resize canvas (preserve pixels) via MCP.
    let resized = mcp_call(
        &mcp,
        42,
        "owo_pixel_resize",
        json!({ "doc_id": "hero", "width": 16, "height": 16, "preserve_pixels": true }),
    );
    assert_eq!(resized["result"]["isError"], json!(false), "{resized}");
    assert_eq!(resized["result"]["structuredContent"]["width"], json!(16));

    // 11. render_preview returns real base64 PNG + MCP image content block matching BLAKE3!
    let preview = mcp_call(
        &mcp,
        43,
        "owo_pixel_render_preview",
        json!({ "doc_id": "hero", "frame_index": 0 }),
    );
    assert_eq!(preview["result"]["isError"], json!(false), "{preview}");
    let sc = &preview["result"]["structuredContent"];
    let b64 = sc["png_base64"].as_str().expect("png_base64 string");
    let raw_png = decode_base64_std(b64);
    assert_eq!(&raw_png[..8], b"\x89PNG\r\n\x1a\n", "valid PNG signature");
    assert_eq!(raw_png.len(), sc["png_bytes"].as_u64().unwrap() as usize);
    assert_eq!(
        blake3::hash(&raw_png).to_hex().to_string(),
        sc["png_blake3"].as_str().unwrap()
    );
    let content = preview["result"]["content"]
        .as_array()
        .expect("content array");
    assert!(
        content.iter().any(|c| c["type"] == json!("image")
            && c["mimeType"] == json!("image/png")
            && c["data"] == json!(b64)),
        "render_preview MCP response must include image content block"
    );

    // 12. Save .opix, export .aseprite, close doc, reopen both .opix & .aseprite!
    let opix_path = workspace.join("hero.opix");
    let ase_path = workspace.join("hero.aseprite");
    let save_res = mcp_call(
        &mcp,
        44,
        "owo_pixel_save",
        json!({ "doc_id": "hero", "path": opix_path.to_string_lossy() }),
    );
    assert_eq!(save_res["result"]["isError"], json!(false), "{save_res}");

    // Security boundary: MCP agent calling `owo_pixel_save` outside workspace MUST fail closed
    // (must use `owo_pixel_export_outside_workspace` so policy/denylist/approval cannot be bypassed).
    let outside_path = dir.join("outside_escape.opix");
    let save_outside = mcp_call(
        &mcp,
        441,
        "owo_pixel_save",
        json!({ "doc_id": "hero", "path": outside_path.to_string_lossy() }),
    );
    assert_eq!(
        save_outside["result"]["isError"],
        json!(true),
        "{save_outside}"
    );
    assert!(
        !outside_path.exists(),
        "outside path must not be written by owo_pixel_save"
    );

    let ase_exp = mcp_call(
        &mcp,
        45,
        "owo_pixel_export",
        json!({ "doc_id": "hero", "path": ase_path.to_string_lossy(), "preset": "aseprite", "format": "aseprite" }),
    );
    assert_eq!(ase_exp["result"]["isError"], json!(false), "{ase_exp}");

    let closed = mcp_call(&mcp, 46, "owo_pixel_close", json!({ "doc_id": "hero" }));
    assert_eq!(closed["result"]["isError"], json!(false), "{closed}");
    assert_eq!(
        closed["result"]["structuredContent"]["open_documents"],
        json!(0)
    );

    let reopened_opix = mcp_call(
        &mcp,
        47,
        "owo_pixel_open",
        json!({ "path": opix_path.to_string_lossy(), "doc_id": "reopened_opix" }),
    );
    assert_eq!(
        reopened_opix["result"]["isError"],
        json!(false),
        "{reopened_opix}"
    );

    let reopened_ase = mcp_call(
        &mcp,
        48,
        "owo_pixel_open",
        json!({ "path": ase_path.to_string_lossy(), "doc_id": "reopened_ase" }),
    );
    assert_eq!(
        reopened_ase["result"]["isError"],
        json!(false),
        "{reopened_ase}"
    );
    assert_eq!(
        reopened_ase["result"]["structuredContent"]["width"],
        json!(16)
    );

    // 13. Verify remaining P0 read-only tools via MCP + CLI.
    for (id, tool, args) in [
        (
            49,
            "owo_pixel_history_list",
            json!({ "doc_id": "reopened_opix" }),
        ),
        (50, "owo_pixel_lock_status", json!({})),
        (51, "owo_pixel_approval_list", json!({})),
    ] {
        let r = mcp_call(&mcp, id, tool, args);
        assert_eq!(r["result"]["isError"], json!(false), "{tool}: {r}");
    }

    let cli_inv =
        parse_cli_invocation(&cli_args(&["--socket", sock.to_str().unwrap(), "doc-list"]))
            .expect("parse doc-list");
    let cli_out = execute_cli(&cli_inv).expect("execute cli doc-list");
    assert_eq!(cli_out["count"], json!(2));

    state.shutdown.store(true, Ordering::SeqCst);
    let _ = handle.join();
    let _ = fs::remove_dir_all(&dir);
}

// ============================================================================
// Tier 3 (Simulation): 64-Doc Lifecycle Without Slot Leaks
// ============================================================================

#[test]
fn tier3_simulation_lifecycle_exceeds_64_docs_without_slot_leaks() {
    let dir = temp_test_dir("tier3");
    let mut engine = PixelEngine::new(PixelConfig::default(), vec![dir.clone()]).expect("engine");
    let mut steps = Vec::new();
    let mut now = 1_000u64;

    // Sequentially create, draw, animate, procgen, undo, redo, and close 70 documents (> MAX_OPEN_DOCUMENTS=64).
    for i in 0..(MAX_OPEN_DOCUMENTS + 6) {
        let doc_id = format!("sim_{i}");
        steps.push(TranscriptStep {
            now_ms: now,
            command: "pixel.doc_create".into(),
            arguments: map_from(
                json!({ "actor": "agent:sim", "doc_id": doc_id, "width": 8, "height": 8 }),
            ),
            expect_error_code: None,
        });
        now += 10;
        steps.push(TranscriptStep {
            now_ms: now,
            command: "pixel.draw_tool".into(),
            arguments: map_from(json!({ "actor": "agent:sim", "doc_id": doc_id, "op": "line", "x0": 0, "y0": 0, "x1": 7, "y1": 7, "rgba": [255, 128, 0, 255] })),
            expect_error_code: None,
        });
        now += 10;
        steps.push(TranscriptStep {
            now_ms: now,
            command: "pixel.undo_redo".into(),
            arguments: map_from(json!({ "actor": "agent:sim", "doc_id": doc_id, "op": "undo" })),
            expect_error_code: None,
        });
        now += 10;
        steps.push(TranscriptStep {
            now_ms: now,
            command: "pixel.doc_close".into(),
            arguments: map_from(json!({ "actor": "agent:sim", "doc_id": doc_id })),
            expect_error_code: None,
        });
        now += 10;
    }

    let summary = engine.replay_transcript(&steps).expect("sim replay");
    assert_eq!(summary.expected_rejections, 0);
    assert_eq!(
        engine.document_count(),
        0,
        "all 70 docs must close cleanly without slot leaks"
    );
    let _ = fs::remove_dir_all(&dir);
}

// ============================================================================
// Tier 4 (Agent Fuzzing): Structured Errors & Zero Panics on Malformed Inputs
// ============================================================================

#[test]
fn tier4_fuzz_new_tools_return_structured_errors_and_never_panic() {
    let dir = temp_test_dir("tier4");
    let mut engine = PixelEngine::new(PixelConfig::default(), vec![dir.clone()]).expect("engine");
    engine
        .dispatch_command(
            "pixel.doc_create",
            &map_from(json!({ "actor": "agent:fuzz", "doc_id": "fdoc", "width": 8, "height": 8 })),
            1,
        )
        .expect("create fuzz doc");

    let bad_cases: Vec<(&str, Value)> = vec![
        (
            "pixel.doc_open",
            json!({ "actor": "agent:fuzz", "path": "../../etc/passwd" }),
        ),
        (
            "pixel.doc_open",
            json!({ "actor": "agent:fuzz", "path": dir.join("missing.aseprite").to_string_lossy() }),
        ),
        (
            "pixel.doc_close",
            json!({ "actor": "agent:fuzz", "doc_id": "nonexistent" }),
        ),
        (
            "pixel.draw_tool",
            json!({ "actor": "agent:fuzz", "doc_id": "fdoc", "op": "bogus" }),
        ),
        (
            "pixel.draw_tool",
            json!({ "actor": "agent:fuzz", "doc_id": "fdoc", "op": "pencil", "points": [] }),
        ),
        (
            "pixel.draw_tool",
            json!({ "actor": "agent:fuzz", "doc_id": "fdoc", "op": "flood_fill", "x": 0, "y": 0, "connectivity": 9, "rgba": [1,2,3,255] }),
        ),
        (
            "pixel.cel_op",
            json!({ "actor": "agent:fuzz", "doc_id": "fdoc", "op": "put", "w": 64, "h": 64, "pixels": [] }),
        ),
        (
            "pixel.cel_op",
            json!({ "actor": "agent:fuzz", "doc_id": "fdoc", "op": "link", "src_frame_id": 99, "dst_frame_id": 1 }),
        ),
        (
            "pixel.transform_cel",
            json!({ "actor": "agent:fuzz", "doc_id": "fdoc", "op": "flip", "axis": "diagonal" }),
        ),
        (
            "pixel.transform_cel",
            json!({ "actor": "agent:fuzz", "doc_id": "fdoc", "op": "rotate90", "rotation": "45deg" }),
        ),
        (
            "pixel.palette_set",
            json!({ "actor": "agent:fuzz", "doc_id": "fdoc", "op": "set_palette", "entries": [] }),
        ),
        (
            "pixel.palette_set",
            json!({ "actor": "agent:fuzz", "doc_id": "fdoc", "op": "remap", "mapping": [99] }),
        ),
        (
            "pixel.frame_mutate",
            json!({ "actor": "agent:fuzz", "doc_id": "fdoc", "op": "reorder", "from_index": 0, "to_index": 99 }),
        ),
        (
            "pixel.frame_mutate",
            json!({ "actor": "agent:fuzz", "doc_id": "fdoc", "op": "duplicate", "index": 99 }),
        ),
        (
            "pixel.layer_mutate",
            json!({ "actor": "agent:fuzz", "doc_id": "fdoc", "op": "add", "kind": "invalid_kind" }),
        ),
        (
            "pixel.noise_generate",
            json!({ "actor": "agent:fuzz", "doc_id": "fdoc", "preset": "rock", "seed": 1, "palette": [] }),
        ),
    ];

    for (idx, (cmd, args)) in bad_cases.into_iter().enumerate() {
        let res = engine.dispatch_command(cmd, &map_from(args), 100 + idx as u64);
        assert!(
            res.is_err(),
            "fuzz case {idx} ({cmd}) must fail closed with structured error"
        );
    }

    let _ = fs::remove_dir_all(&dir);
}
