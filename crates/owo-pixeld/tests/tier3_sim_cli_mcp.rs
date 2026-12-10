//! Tier 3 (Sim, 2-10 s) for PIX-11:
//! Headless scripted CLI and MCP workflows executing the exact same sequence of operations
//! against independent live `owo-pixeld` instances produce bit-identical output artifact
//! `blake3` hashes (`.opix`, `.png`, `render_preview`, and `read_region`).

#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use owo_pixeld::cli::{execute_cli, parse_cli_invocation};
use owo_pixeld::config::PixelConfig;
use owo_pixeld::control::{DaemonOptions, DaemonServer};
use owo_pixeld::mcp::McpServer;
use owo_pixeld::policy::{ApprovalRequirements, McpPolicy, PolicyTier};
use serde_json::{Value, json};

struct SimDaemon {
    root: PathBuf,
    workspace: PathBuf,
    socket: PathBuf,
    state: std::sync::Arc<owo_pixeld::control::DaemonState>,
    handle: Option<thread::JoinHandle<()>>,
}

impl SimDaemon {
    fn start(tag: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let root =
            std::env::temp_dir().join(format!("p11t3-{tag}-{}-{nonce:x}", std::process::id()));
        let workspace = root.join("w");
        let state_dir = root.join("s");
        fs::create_dir_all(&workspace).expect("create workspace");
        let socket = root.join("c.sock");

        let server = DaemonServer::bind(DaemonOptions {
            config: PixelConfig::default(),
            config_path: None,
            state_dir,
            control_socket_path: socket.clone(),
            owod_socket_path: None,
            allowed_roots_override: Some(vec![workspace.clone()]),
            approval_requirements: ApprovalRequirements::default(),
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
            socket,
            state,
            handle: Some(handle),
        }
    }
}

impl Drop for SimDaemon {
    fn drop(&mut self) {
        self.state.shutdown.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn run_cli(socket: &Path, items: &[&str]) -> Value {
    let mut argv = vec!["--socket".to_owned(), socket.to_string_lossy().to_string()];
    argv.extend(items.iter().map(|s| (*s).to_owned()));
    let inv = parse_cli_invocation(&argv).expect("parse cli");
    execute_cli(&inv).expect("exec cli")
}

fn run_mcp(server: &McpServer, id: u64, name: &str, args: Value) -> Value {
    let line = serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": { "name": name, "arguments": args }
    }))
    .expect("encode req");
    let raw_reply = server.handle_line(&line).expect("reply");
    let reply: Value = serde_json::from_str(&raw_reply).expect("decode reply");
    assert_eq!(
        reply["result"]["isError"],
        Value::Bool(false),
        "MCP tool {name} failed: {reply}"
    );
    reply["result"]["structuredContent"].clone()
}

#[test]
fn headless_cli_and_mcp_workflows_produce_bit_identical_artifact_blake3_hashes() {
    let cli_daemon = SimDaemon::start("cli");
    let mcp_daemon = SimDaemon::start("mcp");
    let mcp = McpServer::new(
        mcp_daemon.socket.clone(),
        McpPolicy::for_pixel_mode(PolicyTier::Allow),
        None,
    );

    // --- CLI workflow ---
    let _ = run_cli(
        &cli_daemon.socket,
        &[
            "--actor",
            "agent:sim",
            "new",
            "--doc-id",
            "biome_tile",
            "--width",
            "64",
            "--height",
            "64",
            "--color-mode",
            "indexed4",
        ],
    );
    let _ = run_cli(
        &cli_daemon.socket,
        &[
            "--actor",
            "agent:sim",
            "procgen",
            "--doc-id",
            "biome_tile",
            "--preset",
            "cobblestone_masonry",
            "--seed",
            "1337",
        ],
    );
    let _ = run_cli(
        &cli_daemon.socket,
        &[
            "--actor",
            "agent:sim",
            "palette-op",
            "--doc-id",
            "biome_tile",
            "--index",
            "3",
            "--rgba",
            "220,180,90,255",
        ],
    );
    let _ = run_cli(
        &cli_daemon.socket,
        &[
            "--actor",
            "agent:sim",
            "draw",
            "--doc-id",
            "biome_tile",
            "--label",
            "accent",
            "--edits-json",
            r#"[{"x":0,"y":0,"index":3},{"x":1,"y":1,"index":3},{"x":2,"y":2,"index":3}]"#,
        ],
    );
    let _ = run_cli(
        &cli_daemon.socket,
        &[
            "--actor",
            "agent:sim",
            "layer-op",
            "--doc-id",
            "biome_tile",
            "--op",
            "add",
            "--name",
            "Overlay",
        ],
    );
    let _ = run_cli(
        &cli_daemon.socket,
        &[
            "--actor",
            "agent:sim",
            "timeline-op",
            "--doc-id",
            "biome_tile",
            "--op",
            "add",
            "--duration-ms",
            "80",
        ],
    );
    let _ = run_cli(
        &cli_daemon.socket,
        &[
            "--actor",
            "agent:sim",
            "undo-redo",
            "--doc-id",
            "biome_tile",
            "--op",
            "undo",
        ],
    );
    let _ = run_cli(
        &cli_daemon.socket,
        &[
            "--actor",
            "agent:sim",
            "undo-redo",
            "--doc-id",
            "biome_tile",
            "--op",
            "redo",
        ],
    );
    let cli_region = run_cli(
        &cli_daemon.socket,
        &[
            "read-region",
            "--doc-id",
            "biome_tile",
            "--x",
            "0",
            "--y",
            "0",
            "--w",
            "8",
            "--h",
            "8",
        ],
    );
    let cli_preview = run_cli(
        &cli_daemon.socket,
        &[
            "render-preview",
            "--doc-id",
            "biome_tile",
            "--frame-index",
            "0",
        ],
    );
    let cli_opix = cli_daemon.workspace.join("out.opix");
    let cli_png = cli_daemon.workspace.join("out.png");
    let _ = run_cli(
        &cli_daemon.socket,
        &[
            "--actor",
            "agent:sim",
            "export",
            "--doc-id",
            "biome_tile",
            "--path",
            &cli_opix.to_string_lossy(),
            "--format",
            "opix",
        ],
    );
    let _ = run_cli(
        &cli_daemon.socket,
        &[
            "--actor",
            "agent:sim",
            "export",
            "--doc-id",
            "biome_tile",
            "--path",
            &cli_png.to_string_lossy(),
            "--format",
            "png",
        ],
    );

    // --- MCP workflow (exact same operations) ---
    let _ = run_mcp(
        &mcp,
        1,
        "owo_pixel_new",
        json!({
            "actor": "agent:sim",
            "doc_id": "biome_tile",
            "width": 64,
            "height": 64,
            "color_mode": "indexed4"
        }),
    );
    let _ = run_mcp(
        &mcp,
        2,
        "owo_pixel_procgen",
        json!({
            "actor": "agent:sim",
            "doc_id": "biome_tile",
            "preset": "cobblestone_masonry",
            "seed": 1337
        }),
    );
    let _ = run_mcp(
        &mcp,
        3,
        "owo_pixel_palette_op",
        json!({
            "actor": "agent:sim",
            "doc_id": "biome_tile",
            "index": 3,
            "rgba": [220, 180, 90, 255]
        }),
    );
    let _ = run_mcp(
        &mcp,
        4,
        "owo_pixel_draw",
        json!({
            "actor": "agent:sim",
            "doc_id": "biome_tile",
            "label": "accent",
            "edits": [
                { "x": 0, "y": 0, "index": 3 },
                { "x": 1, "y": 1, "index": 3 },
                { "x": 2, "y": 2, "index": 3 }
            ]
        }),
    );
    let _ = run_mcp(
        &mcp,
        5,
        "owo_pixel_layer_op",
        json!({
            "actor": "agent:sim",
            "doc_id": "biome_tile",
            "op": "add",
            "name": "Overlay"
        }),
    );
    let _ = run_mcp(
        &mcp,
        6,
        "owo_pixel_timeline_op",
        json!({
            "actor": "agent:sim",
            "doc_id": "biome_tile",
            "op": "add",
            "duration_ms": 80
        }),
    );
    let _ = run_mcp(
        &mcp,
        7,
        "owo_pixel_undo_redo",
        json!({ "actor": "agent:sim", "doc_id": "biome_tile", "op": "undo" }),
    );
    let _ = run_mcp(
        &mcp,
        8,
        "owo_pixel_undo_redo",
        json!({ "actor": "agent:sim", "doc_id": "biome_tile", "op": "redo" }),
    );
    let mcp_region = run_mcp(
        &mcp,
        9,
        "owo_pixel_read_region",
        json!({ "doc_id": "biome_tile", "x": 0, "y": 0, "w": 8, "h": 8 }),
    );
    let mcp_preview = run_mcp(
        &mcp,
        10,
        "owo_pixel_render_preview",
        json!({ "doc_id": "biome_tile", "frame_index": 0 }),
    );
    let mcp_opix = mcp_daemon.workspace.join("out.opix");
    let mcp_png = mcp_daemon.workspace.join("out.png");
    let _ = run_mcp(
        &mcp,
        11,
        "owo_pixel_export",
        json!({
            "actor": "agent:sim",
            "doc_id": "biome_tile",
            "path": mcp_opix.to_string_lossy(),
            "format": "opix"
        }),
    );
    let _ = run_mcp(
        &mcp,
        12,
        "owo_pixel_export",
        json!({
            "actor": "agent:sim",
            "doc_id": "biome_tile",
            "path": mcp_png.to_string_lossy(),
            "format": "png"
        }),
    );

    // Compare bit-exact BLAKE3 hashes across CLI and MCP artifacts.
    assert_eq!(cli_region["region_blake3"], mcp_region["region_blake3"]);
    assert_eq!(cli_preview["png_blake3"], mcp_preview["png_blake3"]);

    let cli_opix_bytes = fs::read(&cli_opix).expect("read cli opix");
    let mcp_opix_bytes = fs::read(&mcp_opix).expect("read mcp opix");
    let cli_png_bytes = fs::read(&cli_png).expect("read cli png");
    let mcp_png_bytes = fs::read(&mcp_png).expect("read mcp png");

    let mut cli_hasher = blake3::Hasher::new();
    cli_hasher.update(&cli_opix_bytes);
    cli_hasher.update(&cli_png_bytes);
    let cli_hash = cli_hasher.finalize().to_hex().to_string();

    let mut mcp_hasher = blake3::Hasher::new();
    mcp_hasher.update(&mcp_opix_bytes);
    mcp_hasher.update(&mcp_png_bytes);
    let mcp_hash = mcp_hasher.finalize().to_hex().to_string();

    assert_eq!(cli_hash, mcp_hash, "CLI and MCP artifact BLAKE3 must match");
    println!("CLI_ARTIFACT_BLAKE3={cli_hash}");
    println!("MCP_ARTIFACT_BLAKE3={mcp_hash}");
}

#[test]
fn sim_policy_profile_switching_with_active_human_takeover_lock() {
    let daemon = SimDaemon::start("profiles");
    let mcp_open = McpServer::new(daemon.socket.clone(), McpPolicy::default_open(), None);
    let mcp_prompt = McpServer::new(
        daemon.socket.clone(),
        McpPolicy::for_pixel_mode(PolicyTier::PromptUser),
        None,
    );
    let mcp_ro = McpServer::new(
        daemon.socket.clone(),
        McpPolicy::default_pixel_read_only(),
        None,
    );

    // 1. Default-open creates document directly.
    let _ = run_mcp(
        &mcp_open,
        1,
        "owo_pixel_new",
        json!({ "doc_id": "sim_prof", "width": 16, "height": 16 }),
    );

    // 2. Read-only allows inspect, denies draw.
    let _ = run_mcp(
        &mcp_ro,
        2,
        "owo_pixel_inspect",
        json!({ "doc_id": "sim_prof" }),
    );
    let ro_draw = mcp_ro
        .handle_value(json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "owo_pixel_draw",
                "arguments": { "doc_id": "sim_prof", "edits": [{ "x": 0, "y": 0, "rgba": [10, 20, 30, 255] }] }
            }
        }))
        .expect("ro draw");
    assert_eq!(ro_draw["result"]["isError"], Value::Bool(true));
    assert_eq!(
        ro_draw["result"]["structuredContent"]["code"],
        json!("POLICY_READ_ONLY")
    );

    // 3. Opt-in prompt-user stages approval for draw, succeeds once human confirms.
    let staged = mcp_prompt
        .handle_value(json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "owo_pixel_draw",
                "arguments": { "doc_id": "sim_prof", "edits": [{ "x": 1, "y": 1, "rgba": [255, 0, 0, 255] }] }
            }
        }))
        .expect("staged draw");
    assert_eq!(staged["result"]["isError"], Value::Bool(true));
    assert_eq!(
        staged["result"]["structuredContent"]["code"],
        json!("APPROVAL_REQUIRED")
    );
    let apr_id = staged["result"]["structuredContent"]["details"]["approval_id"]
        .as_str()
        .expect("apr_id")
        .to_owned();
    let token = run_cli(
        &daemon.socket,
        &[
            "--actor",
            "human",
            "approval-confirm",
            "--approval-id",
            &apr_id,
        ],
    )["approval_token"]
        .as_str()
        .expect("token")
        .to_owned();
    let _ = run_mcp(
        &mcp_prompt,
        5,
        "owo_pixel_draw",
        json!({
            "doc_id": "sim_prof",
            "edits": [{ "x": 1, "y": 1, "rgba": [255, 0, 0, 255] }],
            "approval_token": token
        }),
    );

    // 3b. Opt-in prompt-user ALSO gates PromptUser privileged tools against a default-open daemon!
    let sim_cfg = daemon.root.join("pixel.toml");
    let staged_cfg = mcp_prompt
        .handle_value(json!({
            "jsonrpc": "2.0",
            "id": 51,
            "method": "tools/call",
            "params": {
                "name": "owo_pixel_config_write",
                "arguments": {
                    "path": sim_cfg.to_string_lossy(),
                    "config_toml": "schema_version = 1\nlocal_only = true\n"
                }
            }
        }))
        .expect("staged config_write");
    assert_eq!(staged_cfg["result"]["isError"], Value::Bool(true));
    assert_eq!(
        staged_cfg["result"]["structuredContent"]["code"],
        json!("APPROVAL_REQUIRED")
    );
    assert!(!sim_cfg.exists());
    let cfg_apr_id = staged_cfg["result"]["structuredContent"]["details"]["approval_id"]
        .as_str()
        .expect("cfg_apr_id")
        .to_owned();
    let cfg_token = run_cli(
        &daemon.socket,
        &[
            "--actor",
            "human",
            "approval-confirm",
            "--approval-id",
            &cfg_apr_id,
        ],
    )["approval_token"]
        .as_str()
        .expect("cfg_token")
        .to_owned();
    let _ = run_mcp(
        &mcp_prompt,
        52,
        "owo_pixel_config_write",
        json!({
            "path": sim_cfg.to_string_lossy(),
            "config_toml": "schema_version = 1\nlocal_only = true\n",
            "approval_token": cfg_token
        }),
    );
    assert!(sim_cfg.is_file());

    // 4. Active Instant Human Takeover Lock blocks default-open agent writes until human releases.
    let _ = run_cli(
        &daemon.socket,
        &["--actor", "human", "lock-engage", "--reason", "sim lock"],
    );
    let locked = mcp_open
        .handle_value(json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "owo_pixel_draw",
                "arguments": { "doc_id": "sim_prof", "edits": [{ "x": 2, "y": 2, "rgba": [0, 255, 0, 255] }] }
            }
        }))
        .expect("locked draw");
    assert_eq!(locked["result"]["isError"], Value::Bool(true));
    assert_eq!(
        locked["result"]["structuredContent"]["code"],
        json!("CONFLICT")
    );
    let _ = run_cli(&daemon.socket, &["--actor", "human", "lock-release"]);
    let _ = run_mcp(
        &mcp_open,
        7,
        "owo_pixel_draw",
        json!({ "doc_id": "sim_prof", "edits": [{ "x": 2, "y": 2, "rgba": [0, 255, 0, 255] }] }),
    );
}
