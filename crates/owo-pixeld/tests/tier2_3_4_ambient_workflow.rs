//! Tier 2 (Integration), Tier 3 (Sim), and Tier 4 (Agent Fuzzing) for PIX-16:
//! Custom OwO Mux ambient animation preset, exporter (`owo_mux_ambient`), and
//! 1:1 CLI + MCP (`owo_pixel_*`) agent-authored workflow.

#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use owo_pixel_io::{GIF89A_HEADER, PNG_SIGNATURE};
use owo_pixeld::cli::{execute_cli, parse_cli_invocation};
use owo_pixeld::config::PixelConfig;
use owo_pixeld::control::{DaemonOptions, DaemonServer};
use owo_pixeld::mcp::McpServer;
use owo_pixeld::policy::{McpPolicy, PolicyTier};
use serde_json::{Value, json};

struct LiveDaemon {
    root: PathBuf,
    workspace: PathBuf,
    outside: PathBuf,
    socket: PathBuf,
    state: std::sync::Arc<owo_pixeld::control::DaemonState>,
    handle: Option<thread::JoinHandle<()>>,
}

impl LiveDaemon {
    fn start(tag: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!("p16-{tag}-{}-{nonce:x}", std::process::id()));
        let workspace = root.join("w");
        let outside = root.join("o");
        let state_dir = root.join("s");
        fs::create_dir_all(&workspace).expect("create workspace");
        fs::create_dir_all(&outside).expect("create outside");
        let socket = root.join("c.sock");

        let server = DaemonServer::bind(DaemonOptions {
            config: PixelConfig::default(),
            config_path: None,
            state_dir,
            control_socket_path: socket.clone(),
            owod_socket_path: None,
            allowed_roots_override: Some(vec![workspace.clone()]),
            approval_requirements: owo_pixeld::policy::ApprovalRequirements::default(),
        })
        .expect("bind daemon");
        let state = server.state();
        let handle = thread::spawn(move || {
            let _ = server.serve();
        });
        thread::sleep(Duration::from_millis(20));

        Self {
            root,
            workspace,
            outside,
            socket,
            state,
            handle: Some(handle),
        }
    }
}

impl Drop for LiveDaemon {
    fn drop(&mut self) {
        self.state.shutdown.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn mcp_call(server: &McpServer, id: u64, name: &str, arguments: Value) -> Value {
    server
        .handle_value(json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": name,
                "arguments": arguments,
            }
        }))
        .expect("tools/call must return response")
}

fn run_cli(socket: &Path, items: &[&str]) -> Result<Value, owo_pixeld::error::DaemonError> {
    let mut argv = vec!["--socket".to_owned(), socket.to_string_lossy().to_string()];
    argv.extend(items.iter().map(|s| (*s).to_owned()));
    let inv = parse_cli_invocation(&argv)?;
    execute_cli(&inv)
}

fn png_dimensions(bytes: &[u8]) -> (u32, u32) {
    assert!(bytes.len() >= 24);
    assert_eq!(&bytes[0..8], &PNG_SIGNATURE);
    assert_eq!(&bytes[12..16], b"IHDR");
    let w = u32::from_be_bytes(bytes[16..20].try_into().expect("w"));
    let h = u32::from_be_bytes(bytes[20..24].try_into().expect("h"));
    (w, h)
}

fn author_via_cli(daemon: &LiveDaemon, doc_id: &str) -> (Value, Vec<u8>, String, Vec<u8>) {
    run_cli(
        &daemon.socket,
        &[
            "new",
            "--doc-id",
            doc_id,
            "--width",
            "160",
            "--height",
            "18",
            "--color-mode",
            "indexed8",
        ],
    )
    .expect("cli new 160x18");
    run_cli(
        &daemon.socket,
        &[
            "layer-op", "--doc-id", doc_id, "--op", "add", "--name", "shimmer",
        ],
    )
    .expect("cli add layer");
    run_cli(
        &daemon.socket,
        &[
            "timeline-op",
            "--doc-id",
            doc_id,
            "--op",
            "set_duration",
            "--index",
            "0",
            "--duration-ms",
            "41",
        ],
    )
    .expect("cli set frame 0 duration");
    for _ in 1..4 {
        run_cli(
            &daemon.socket,
            &[
                "timeline-op",
                "--doc-id",
                doc_id,
                "--op",
                "add",
                "--duration-ms",
                "41",
            ],
        )
        .expect("cli add frame");
    }
    for (idx, frame_id) in [(0u32, "1"), (1, "2"), (2, "3"), (3, "4")] {
        let seed = (1000 + idx).to_string();
        run_cli(
            &daemon.socket,
            &[
                "procgen",
                "--doc-id",
                doc_id,
                "--preset",
                "ice",
                "--seed",
                &seed,
                "--layer-id",
                "1",
                "--frame-id",
                frame_id,
            ],
        )
        .expect("cli procgen base");
        run_cli(
            &daemon.socket,
            &[
                "palette-op",
                "--doc-id",
                doc_id,
                "--index",
                "255",
                "--rgba",
                "0,0,0,0",
            ],
        )
        .expect("cli set transparent index");
        let edits = json!([
            { "x": (idx * 20) as i32, "y": 4, "index": 12 },
            { "x": (idx * 20 + 1) as i32, "y": 5, "index": 15 }
        ])
        .to_string();
        run_cli(
            &daemon.socket,
            &[
                "draw",
                "--doc-id",
                doc_id,
                "--layer-id",
                "2",
                "--frame-id",
                frame_id,
                "--edits-json",
                &edits,
            ],
        )
        .expect("cli draw shimmer");
    }
    run_cli(
        &daemon.socket,
        &[
            "timeline-op",
            "--doc-id",
            doc_id,
            "--op",
            "add_tag",
            "--name",
            "ambient_loop",
            "--from-frame",
            "0",
            "--to-frame",
            "3",
            "--direction",
            "forward",
        ],
    )
    .expect("cli add_tag");

    let manifest_path = daemon.workspace.join("aurora_sliver.json");
    let export_val = run_cli(
        &daemon.socket,
        &[
            "export",
            "--doc-id",
            doc_id,
            "--format",
            "owo_mux_ambient",
            "--path",
            &manifest_path.to_string_lossy(),
            "--id",
            "aurora_sliver",
            "--label",
            "Aurora Sliver",
            "--fps",
            "24",
            "--tag",
            "ambient_loop",
            "--loop",
            "true",
            "--gif-preview",
            "true",
        ],
    )
    .expect("cli export owo_mux_ambient");

    let png = fs::read(daemon.workspace.join("aurora_sliver.png")).expect("read cli png");
    let json = fs::read_to_string(&manifest_path).expect("read cli json");
    let gif = fs::read(daemon.workspace.join("aurora_sliver.gif")).expect("read cli gif");
    (export_val, png, json, gif)
}

fn author_via_mcp(daemon: &LiveDaemon, doc_id: &str) -> (Value, Vec<u8>, String, Vec<u8>) {
    let mcp = McpServer::new(
        daemon.socket.clone(),
        McpPolicy::for_pixel_mode(PolicyTier::Allow),
        None,
    );
    let r = mcp_call(
        &mcp,
        1,
        "owo_pixel_new",
        json!({ "doc_id": doc_id, "width": 160, "height": 18, "color_mode": "indexed8" }),
    );
    assert_eq!(r["result"]["isError"], json!(false), "mcp new: {r}");
    let r = mcp_call(
        &mcp,
        2,
        "owo_pixel_layer_op",
        json!({ "doc_id": doc_id, "op": "add", "name": "shimmer" }),
    );
    assert_eq!(r["result"]["isError"], json!(false), "mcp layer_op: {r}");
    let r = mcp_call(
        &mcp,
        3,
        "owo_pixel_timeline_op",
        json!({ "doc_id": doc_id, "op": "set_duration", "index": 0, "duration_ms": 41 }),
    );
    assert_eq!(r["result"]["isError"], json!(false), "mcp set_dur: {r}");
    for i in 1..4u64 {
        let r = mcp_call(
            &mcp,
            10 + i,
            "owo_pixel_timeline_op",
            json!({ "doc_id": doc_id, "op": "add", "duration_ms": 41 }),
        );
        assert_eq!(r["result"]["isError"], json!(false), "mcp add frame: {r}");
    }
    for (idx, frame_id) in [(0u64, 1u64), (1, 2), (2, 3), (3, 4)] {
        let r = mcp_call(
            &mcp,
            20 + idx,
            "owo_pixel_procgen",
            json!({
                "doc_id": doc_id,
                "preset": "ice",
                "seed": 1000 + idx,
                "layer_id": 1,
                "frame_id": frame_id
            }),
        );
        assert_eq!(r["result"]["isError"], json!(false), "mcp procgen: {r}");
        let r = mcp_call(
            &mcp,
            25 + idx,
            "owo_pixel_palette_op",
            json!({
                "doc_id": doc_id,
                "index": 255,
                "rgba": [0, 0, 0, 0]
            }),
        );
        assert_eq!(r["result"]["isError"], json!(false), "mcp palette_op: {r}");
        let r = mcp_call(
            &mcp,
            30 + idx,
            "owo_pixel_draw",
            json!({
                "doc_id": doc_id,
                "layer_id": 2,
                "frame_id": frame_id,
                "edits": [
                    { "x": (idx * 20) as i32, "y": 4, "index": 12 },
                    { "x": (idx * 20 + 1) as i32, "y": 5, "index": 15 }
                ]
            }),
        );
        assert_eq!(r["result"]["isError"], json!(false), "mcp draw: {r}");
    }
    let r = mcp_call(
        &mcp,
        40,
        "owo_pixel_timeline_op",
        json!({
            "doc_id": doc_id,
            "op": "add_tag",
            "name": "ambient_loop",
            "from_frame": 0,
            "to_frame": 3,
            "direction": "forward"
        }),
    );
    assert_eq!(r["result"]["isError"], json!(false), "mcp add_tag: {r}");

    let manifest_path = daemon.workspace.join("aurora_sliver.json");
    let export_resp = mcp_call(
        &mcp,
        41,
        "owo_pixel_export",
        json!({
            "doc_id": doc_id,
            "format": "owo_mux_ambient",
            "path": manifest_path.to_string_lossy(),
            "id": "aurora_sliver",
            "label": "Aurora Sliver",
            "fps": 24,
            "tag": "ambient_loop",
            "loop": true,
            "gif_preview": true
        }),
    );
    assert_eq!(
        export_resp["result"]["isError"],
        json!(false),
        "mcp export: {export_resp}"
    );
    let export_val = export_resp["result"]["structuredContent"].clone();
    let png = fs::read(daemon.workspace.join("aurora_sliver.png")).expect("read mcp png");
    let json = fs::read_to_string(&manifest_path).expect("read mcp json");
    let gif = fs::read(daemon.workspace.join("aurora_sliver.gif")).expect("read mcp gif");
    (export_val, png, json, gif)
}

#[test]
fn tier2_live_cli_and_mcp_author_valid_mux_ambient_bundle() {
    let daemon = LiveDaemon::start("t2");
    let presets = run_cli(&daemon.socket, &["list-presets"]).expect("list-presets");
    assert_eq!(
        presets["ambient_presets"],
        json!(["owo_mux_ambient"]),
        "list-presets must advertise owo_mux_ambient"
    );

    let (cli_export, cli_png, cli_json, cli_gif) = author_via_cli(&daemon, "ambient_t2");
    assert_eq!(png_dimensions(&cli_png), (160 * 4, 18));
    assert!(cli_gif.starts_with(GIF89A_HEADER));

    let manifest_val: Value = serde_json::from_str(&cli_json).expect("valid json manifest");
    assert_eq!(manifest_val["schema_version"], json!(1));
    assert_eq!(manifest_val["id"], json!("aurora_sliver"));
    assert_eq!(manifest_val["label"], json!("Aurora Sliver"));
    assert_eq!(manifest_val["width"], json!(160));
    assert_eq!(manifest_val["height"], json!(18));
    assert_eq!(manifest_val["fps"], json!(24));
    assert_eq!(manifest_val["frame_count"], json!(4));
    assert_eq!(manifest_val["frame_durations_ms"], json!([41, 41, 41, 41]));
    assert_eq!(manifest_val["loop"], json!(true));
    assert_eq!(manifest_val["sheet_png"], json!("aurora_sliver.png"));
    assert_eq!(manifest_val["blake3"], cli_export["sheet_blake3"]);
}

#[test]
fn tier3_sim_cli_and_mcp_produce_bit_identical_blake3_hashes() {
    let daemon_cli = LiveDaemon::start("t3c");
    let daemon_mcp = LiveDaemon::start("t3m");

    let (cli_export, cli_png, cli_json, cli_gif) = author_via_cli(&daemon_cli, "ambient_cli");
    let (mcp_export, mcp_png, mcp_json, mcp_gif) = author_via_mcp(&daemon_mcp, "ambient_mcp");

    assert_eq!(cli_export["sheet_blake3"], mcp_export["sheet_blake3"]);
    assert_eq!(cli_export["manifest_blake3"], mcp_export["manifest_blake3"]);
    assert_eq!(cli_export["bundle_blake3"], mcp_export["bundle_blake3"]);
    assert_eq!(cli_png, mcp_png);
    assert_eq!(cli_json, mcp_json);
    assert_eq!(cli_gif, mcp_gif);
}

#[test]
fn tier4_fuzz_invalid_dimensions_traversal_and_malformed_tags_fail_closed_zero_partial_writes() {
    let daemon = LiveDaemon::start("fuzz");
    let mcp = McpServer::new(
        daemon.socket.clone(),
        McpPolicy::for_pixel_mode(PolicyTier::Allow),
        None,
    );

    // 1. Oversized ambient dimensions (257x18 and 160x65) rejected fail-closed with zero partial writes
    for (doc_id, w, h) in [("too_wide", 257u64, 18u64), ("too_tall", 160, 65)] {
        let r = mcp_call(
            &mcp,
            100,
            "owo_pixel_new",
            json!({ "doc_id": doc_id, "width": w, "height": h }),
        );
        assert_eq!(r["result"]["isError"], json!(false));

        let target = daemon.workspace.join(format!("{doc_id}.json"));
        let res = mcp_call(
            &mcp,
            101,
            "owo_pixel_export",
            json!({
                "doc_id": doc_id,
                "format": "owo_mux_ambient",
                "path": target.to_string_lossy(),
                "id": doc_id,
            }),
        );
        assert_eq!(
            res["result"]["isError"],
            json!(true),
            "{w}x{h} must fail closed"
        );
        assert!(!target.exists());
        assert!(!target.with_extension("png").exists());
    }

    // 2. Zero dimension (0x18) rejected at document creation
    let zero_res = mcp_call(
        &mcp,
        102,
        "owo_pixel_new",
        json!({ "doc_id": "zero_w", "width": 0, "height": 18 }),
    );
    assert_eq!(zero_res["result"]["isError"], json!(true));

    // 3. Valid 160x18 doc: path traversal & outside-workspace & malformed tag rejected with zero partial writes
    let ok_new = mcp_call(
        &mcp,
        103,
        "owo_pixel_new",
        json!({ "doc_id": "valid_ambient", "width": 160, "height": 18 }),
    );
    assert_eq!(ok_new["result"]["isError"], json!(false));

    let bad_paths = [
        daemon.workspace.join("../escape.json"),
        daemon.outside.join("escape.json"),
        PathBuf::from("../../etc/passwd.json"),
    ];
    for (idx, bad) in bad_paths.iter().enumerate() {
        let res = mcp_call(
            &mcp,
            200 + idx as u64,
            "owo_pixel_export",
            json!({
                "doc_id": "valid_ambient",
                "format": "owo_mux_ambient",
                "path": bad.to_string_lossy(),
                "id": "escape_attempt",
            }),
        );
        assert_eq!(res["result"]["isError"], json!(true), "must reject {bad:?}");
        assert!(!daemon.outside.join("escape.json").exists());
        assert!(!daemon.outside.join("escape.png").exists());
    }

    // 4. Malformed animation tags (from > to, out-of-bounds, bad direction, nonexistent tag on export)
    let bad_tag_cases = [
        json!({ "doc_id": "valid_ambient", "op": "add_tag", "name": "bad_range", "from_frame": 2, "to_frame": 0, "direction": "forward" }),
        json!({ "doc_id": "valid_ambient", "op": "add_tag", "name": "oob", "from_frame": 0, "to_frame": 9, "direction": "forward" }),
        json!({ "doc_id": "valid_ambient", "op": "add_tag", "name": "bad_dir", "from_frame": 0, "to_frame": 0, "direction": "sideways" }),
        json!({ "doc_id": "valid_ambient", "op": "add_tag", "name": "non_str_dir", "from_frame": 0, "to_frame": 0, "direction": 123 }),
    ];
    for (idx, args) in bad_tag_cases.iter().enumerate() {
        let res = mcp_call(
            &mcp,
            300 + idx as u64,
            "owo_pixel_timeline_op",
            args.clone(),
        );
        assert_eq!(
            res["result"]["isError"],
            json!(true),
            "bad tag must fail: {args}"
        );
    }

    let missing_tag_path = daemon.workspace.join("missing_tag.json");
    let res = mcp_call(
        &mcp,
        310,
        "owo_pixel_export",
        json!({
            "doc_id": "valid_ambient",
            "format": "owo_mux_ambient",
            "path": missing_tag_path.to_string_lossy(),
            "id": "valid_ambient",
            "tag": "does_not_exist",
        }),
    );
    assert_eq!(res["result"]["isError"], json!(true));
    assert!(!missing_tag_path.exists());
    assert!(!missing_tag_path.with_extension("png").exists());
}
