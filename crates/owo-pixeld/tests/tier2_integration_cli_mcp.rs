//! Tier 2 (Integration, 1-5 s) for PIX-11:
//! Every Read-Only, Workspace Write, and Pillar 5 `prompt-user` Micro-Approval gate
//! tested end-to-end against a live `owo-pixeld` over `0600` `AF_UNIX` `control.sock`.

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
        Self::start_with_options(tag, ApprovalRequirements::default(), true)
    }

    fn start_with_approvals(tag: &str, approval_requirements: ApprovalRequirements) -> Self {
        Self::start_with_options(tag, approval_requirements, true)
    }

    fn start_with_default_roots(tag: &str) -> Self {
        Self::start_with_options(tag, ApprovalRequirements::default(), false)
    }

    fn start_with_options(
        tag: &str,
        approval_requirements: ApprovalRequirements,
        override_workspace: bool,
    ) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let root =
            std::env::temp_dir().join(format!("p11t2-{tag}-{}-{nonce:x}", std::process::id()));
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
            allowed_roots_override: if override_workspace {
                Some(vec![workspace.clone()])
            } else {
                None
            },
            approval_requirements,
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

#[test]
fn all_read_only_and_workspace_write_tools_work_end_to_end_via_cli_and_mcp() {
    let daemon = LiveDaemon::start("rw");
    let mcp_allow = McpServer::new(
        daemon.socket.clone(),
        McpPolicy::for_pixel_mode(PolicyTier::Allow),
        None,
    );
    let mcp_ro = McpServer::new(
        daemon.socket.clone(),
        McpPolicy::default_pixel_read_only(),
        None,
    );

    // 1. MCP `initialize` + `tools/list` under read-only vs allow.
    let ro_list = mcp_ro
        .handle_value(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }))
        .expect("ro tools/list");
    let expected_ro = owo_pixeld::parity::PARITY_TOOLS
        .iter()
        .filter(|t| t.tier == owo_pixeld::parity::ToolTier::ReadOnly)
        .count();
    assert_eq!(
        ro_list["result"]["tools"].as_array().map(Vec::len),
        Some(expected_ro)
    );

    let allow_list = mcp_allow
        .handle_value(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }))
        .expect("allow tools/list");
    assert_eq!(
        allow_list["result"]["tools"].as_array().map(Vec::len),
        Some(owo_pixeld::parity::PARITY_TOOLS.len())
    );

    // 2. Read-only MCP policy rejects write tools & unknown tools fail-closed.
    let denied_write = mcp_call(
        &mcp_ro,
        3,
        "owo_pixel_new",
        json!({ "doc_id": "blocked", "width": 16, "height": 16 }),
    );
    assert_eq!(denied_write["result"]["isError"], Value::Bool(true));
    assert_eq!(
        denied_write["result"]["structuredContent"]["code"],
        json!("POLICY_READ_ONLY")
    );

    let denied_unknown = mcp_call(&mcp_allow, 4, "owo_pixel_drop_table", json!({}));
    assert_eq!(denied_unknown["result"]["isError"], Value::Bool(true));
    assert_eq!(
        denied_unknown["result"]["structuredContent"]["code"],
        json!("UNKNOWN_TOOL")
    );

    // 3. Anti-spoofing: MCP caller claiming actor="human" is rejected fail-closed.
    let spoof = mcp_call(
        &mcp_allow,
        5,
        "owo_pixel_new",
        json!({ "doc_id": "spoof", "width": 16, "height": 16, "actor": "human" }),
    );
    assert_eq!(spoof["result"]["isError"], Value::Bool(true));
    assert_eq!(
        spoof["result"]["structuredContent"]["code"],
        json!("POLICY_DENIED")
    );

    // 4. Exercise all 8 Workspace Write + 4 Read-Only tools via MCP against live daemon.
    let created = mcp_call(
        &mcp_allow,
        10,
        "owo_pixel_new",
        json!({ "doc_id": "sprite1", "width": 16, "height": 16, "color_mode": "rgba32" }),
    );
    assert_eq!(created["result"]["isError"], Value::Bool(false));

    let presets = mcp_call(&mcp_ro, 11, "owo_pixel_list_presets", json!({}));
    assert_eq!(presets["result"]["isError"], Value::Bool(false));
    assert_eq!(
        presets["result"]["structuredContent"]["biomes"]
            .as_array()
            .map(Vec::len),
        Some(8)
    );

    let pal = mcp_call(
        &mcp_allow,
        12,
        "owo_pixel_palette_op",
        json!({ "doc_id": "sprite1", "index": 1, "rgba": [255, 64, 32, 255] }),
    );
    assert_eq!(pal["result"]["isError"], Value::Bool(false));

    let procgen = mcp_call(
        &mcp_allow,
        13,
        "owo_pixel_procgen",
        json!({ "doc_id": "sprite1", "preset": "red_rock_canyon", "seed": 42 }),
    );
    assert_eq!(procgen["result"]["isError"], Value::Bool(false));

    let drawn = mcp_call(
        &mcp_allow,
        14,
        "owo_pixel_draw",
        json!({
            "doc_id": "sprite1",
            "label": "mcp_stroke",
            "edits": [
                { "x": 1, "y": 1, "rgba": [10, 20, 30, 255] },
                { "x": 2, "y": 1, "rgba": [40, 50, 60, 255] }
            ]
        }),
    );
    assert_eq!(drawn["result"]["isError"], Value::Bool(false));

    let layer = mcp_call(
        &mcp_allow,
        15,
        "owo_pixel_layer_op",
        json!({ "doc_id": "sprite1", "op": "add", "name": "Highlights" }),
    );
    assert_eq!(layer["result"]["isError"], Value::Bool(false));
    assert_eq!(
        layer["result"]["structuredContent"]["layer_count"],
        json!(2)
    );

    let frame = mcp_call(
        &mcp_allow,
        16,
        "owo_pixel_timeline_op",
        json!({ "doc_id": "sprite1", "op": "add", "duration_ms": 120 }),
    );
    assert_eq!(frame["result"]["isError"], Value::Bool(false));
    assert_eq!(
        frame["result"]["structuredContent"]["frame_count"],
        json!(2)
    );

    let undone = mcp_call(
        &mcp_allow,
        17,
        "owo_pixel_undo_redo",
        json!({ "doc_id": "sprite1", "op": "undo" }),
    );
    assert_eq!(undone["result"]["isError"], Value::Bool(false));
    let redone = mcp_call(
        &mcp_allow,
        18,
        "owo_pixel_undo_redo",
        json!({ "doc_id": "sprite1", "op": "redo" }),
    );
    assert_eq!(redone["result"]["isError"], Value::Bool(false));

    // Read-Only tools via MCP (`inspect`, `read_region`, `render_preview`).
    let inspected = mcp_call(
        &mcp_ro,
        19,
        "owo_pixel_inspect",
        json!({ "doc_id": "sprite1" }),
    );
    assert_eq!(inspected["result"]["isError"], Value::Bool(false));
    assert_eq!(inspected["result"]["structuredContent"]["width"], json!(16));

    let region = mcp_call(
        &mcp_ro,
        20,
        "owo_pixel_read_region",
        json!({ "doc_id": "sprite1", "x": 1, "y": 1, "w": 2, "h": 1 }),
    );
    assert_eq!(region["result"]["isError"], Value::Bool(false));
    assert_eq!(
        region["result"]["structuredContent"]["pixels"],
        json!([[10, 20, 30, 255], [40, 50, 60, 255]])
    );

    let preview = mcp_call(
        &mcp_ro,
        21,
        "owo_pixel_render_preview",
        json!({ "doc_id": "sprite1", "frame_index": 0 }),
    );
    assert_eq!(preview["result"]["isError"], Value::Bool(false));
    let mcp_png_hash = preview["result"]["structuredContent"]["png_blake3"]
        .as_str()
        .expect("png_blake3")
        .to_owned();

    // Workspace export via MCP succeeds inside allowed root & rejects outside root.
    let ws_png = daemon.workspace.join("mcp_out.png");
    let exported = mcp_call(
        &mcp_allow,
        22,
        "owo_pixel_export",
        json!({ "doc_id": "sprite1", "path": ws_png.to_string_lossy(), "format": "png" }),
    );
    assert_eq!(exported["result"]["isError"], Value::Bool(false));
    assert!(ws_png.is_file());

    let outside_attempt = mcp_call(
        &mcp_allow,
        23,
        "owo_pixel_export",
        json!({
            "doc_id": "sprite1",
            "path": daemon.outside.join("escape.png").to_string_lossy(),
            "format": "png"
        }),
    );
    assert_eq!(outside_attempt["result"]["isError"], Value::Bool(true));

    // CLI parity read on the exact same document returns identical preview hash.
    let cli_preview = run_cli(&daemon.socket, &["render-preview", "--doc-id", "sprite1"])
        .expect("cli render-preview");
    assert_eq!(cli_preview["png_blake3"], json!(mcp_png_hash));
}

#[test]
fn pillar5_micro_approval_cards_gate_all_three_privileged_actions() {
    let daemon = LiveDaemon::start_with_approvals("p5", ApprovalRequirements::all_required());
    let mcp_allow = McpServer::new(
        daemon.socket.clone(),
        McpPolicy::for_pixel_mode(PolicyTier::Allow),
        None,
    );

    // Seed a document.
    let _ = run_cli(
        &daemon.socket,
        &[
            "new",
            "--doc-id",
            "golden",
            "--width",
            "16",
            "--height",
            "16",
            "--color-mode",
            "rgba32",
        ],
    )
    .expect("create golden doc");

    // --- 1. baseline_overwrite ---
    let baseline_path = daemon.workspace.join("golden_baseline.png");
    fs::write(&baseline_path, b"OLD_BASELINE_BYTES").expect("seed old baseline");

    let stage1 = mcp_call(
        &mcp_allow,
        100,
        "owo_pixel_baseline_overwrite",
        json!({
            "doc_id": "golden",
            "path": baseline_path.to_string_lossy(),
            "format": "png"
        }),
    );
    assert_eq!(stage1["result"]["isError"], Value::Bool(true));
    assert_eq!(
        stage1["result"]["structuredContent"]["code"],
        json!("APPROVAL_REQUIRED")
    );
    let apr1 = stage1["result"]["structuredContent"]["details"]["approval_id"]
        .as_str()
        .expect("approval_id")
        .to_owned();
    // Disk MUST remain untouched before human approval.
    assert_eq!(
        fs::read(&baseline_path).expect("read"),
        b"OLD_BASELINE_BYTES"
    );

    // Agent cannot self-approve.
    assert!(
        run_cli(
            &daemon.socket,
            &[
                "--actor",
                "agent:mcp",
                "approval-confirm",
                "--approval-id",
                &apr1,
            ],
        )
        .is_err()
    );

    // Human confirms -> returns single-use token.
    let confirmed1 = run_cli(
        &daemon.socket,
        &[
            "--actor",
            "human",
            "approval-confirm",
            "--approval-id",
            &apr1,
        ],
    )
    .expect("human confirm baseline_overwrite");
    let tok1 = confirmed1["approval_token"]
        .as_str()
        .expect("approval_token")
        .to_owned();

    // Forged token fails closed.
    let forged = mcp_call(
        &mcp_allow,
        101,
        "owo_pixel_baseline_overwrite",
        json!({
            "doc_id": "golden",
            "path": baseline_path.to_string_lossy(),
            "format": "png",
            "approval_token": "tok_forged_00000000000000000000000000"
        }),
    );
    assert_eq!(forged["result"]["isError"], Value::Bool(true));
    assert_eq!(
        forged["result"]["structuredContent"]["code"],
        json!("POLICY_DENIED")
    );

    // Approved token succeeds & overwrites baseline atomically.
    let ok1 = mcp_call(
        &mcp_allow,
        102,
        "owo_pixel_baseline_overwrite",
        json!({
            "doc_id": "golden",
            "path": baseline_path.to_string_lossy(),
            "format": "png",
            "approval_token": tok1
        }),
    );
    assert_eq!(ok1["result"]["isError"], Value::Bool(false));
    assert_ne!(
        fs::read(&baseline_path).expect("read"),
        b"OLD_BASELINE_BYTES"
    );

    // Replaying consumed token fails closed.
    let replay1 = mcp_call(
        &mcp_allow,
        103,
        "owo_pixel_baseline_overwrite",
        json!({
            "doc_id": "golden",
            "path": baseline_path.to_string_lossy(),
            "format": "png",
            "approval_token": tok1
        }),
    );
    assert_eq!(replay1["result"]["isError"], Value::Bool(true));
    assert_eq!(
        replay1["result"]["structuredContent"]["code"],
        json!("POLICY_DENIED")
    );

    // --- 2. export_outside_workspace ---
    let ext_path = daemon.outside.join("approved_external.opix");
    let stage2 = mcp_call(
        &mcp_allow,
        200,
        "owo_pixel_export_outside_workspace",
        json!({
            "doc_id": "golden",
            "path": ext_path.to_string_lossy(),
            "format": "opix"
        }),
    );
    assert_eq!(stage2["result"]["isError"], Value::Bool(true));
    assert_eq!(
        stage2["result"]["structuredContent"]["code"],
        json!("APPROVAL_REQUIRED")
    );
    assert!(!ext_path.exists());
    let apr2 = stage2["result"]["structuredContent"]["details"]["approval_id"]
        .as_str()
        .expect("apr2")
        .to_owned();
    let tok2 = run_cli(
        &daemon.socket,
        &[
            "--actor",
            "human",
            "approval-confirm",
            "--approval-id",
            &apr2,
        ],
    )
    .expect("confirm export_outside_workspace")["approval_token"]
        .as_str()
        .expect("tok2")
        .to_owned();

    // Swapping target path with approved token MUST fail closed.
    let swapped = mcp_call(
        &mcp_allow,
        201,
        "owo_pixel_export_outside_workspace",
        json!({
            "doc_id": "golden",
            "path": daemon.outside.join("different.opix").to_string_lossy(),
            "format": "opix",
            "approval_token": tok2
        }),
    );
    assert_eq!(swapped["result"]["isError"], Value::Bool(true));
    assert_eq!(
        swapped["result"]["structuredContent"]["code"],
        json!("POLICY_DENIED")
    );

    // Exact approved path succeeds.
    let ok2 = mcp_call(
        &mcp_allow,
        202,
        "owo_pixel_export_outside_workspace",
        json!({
            "doc_id": "golden",
            "path": ext_path.to_string_lossy(),
            "format": "opix",
            "approval_token": tok2
        }),
    );
    assert_eq!(ok2["result"]["isError"], Value::Bool(false));
    assert!(ext_path.is_file());

    // --- 3. config_write ---
    let cfg_path = daemon.root.join("pixel.toml");
    // Attempting to target mcp-policy.toml via config_write MUST be rejected fail-closed.
    let policy_target_attempt = mcp_call(
        &mcp_allow,
        299,
        "owo_pixel_config_write",
        json!({
            "path": daemon.root.join("mcp-policy.toml").to_string_lossy(),
            "config_toml": "schema_version = 1\nlocal_only = true\n"
        }),
    );
    assert_eq!(
        policy_target_attempt["result"]["isError"],
        Value::Bool(true)
    );

    // Invalid config (violating local_only=true) is rejected even before staging.
    let bad_cfg = mcp_call(
        &mcp_allow,
        300,
        "owo_pixel_config_write",
        json!({
            "path": cfg_path.to_string_lossy(),
            "config_toml": "schema_version = 1\nlocal_only = false\n"
        }),
    );
    assert_eq!(bad_cfg["result"]["isError"], Value::Bool(true));
    assert!(!cfg_path.exists());

    let valid_toml =
        "schema_version = 1\nlocal_only = true\n[canvas]\nmax_width = 512\nmax_height = 512\n";
    let stage3 = mcp_call(
        &mcp_allow,
        301,
        "owo_pixel_config_write",
        json!({
            "path": cfg_path.to_string_lossy(),
            "config_toml": valid_toml
        }),
    );
    assert_eq!(stage3["result"]["isError"], Value::Bool(true));
    assert_eq!(
        stage3["result"]["structuredContent"]["code"],
        json!("APPROVAL_REQUIRED")
    );
    assert!(!cfg_path.exists());
    let apr3 = stage3["result"]["structuredContent"]["details"]["approval_id"]
        .as_str()
        .expect("apr3")
        .to_owned();
    let tok3 = run_cli(
        &daemon.socket,
        &[
            "--actor",
            "human",
            "approval-confirm",
            "--approval-id",
            &apr3,
        ],
    )
    .expect("confirm config_write")["approval_token"]
        .as_str()
        .expect("tok3")
        .to_owned();

    let ok3 = mcp_call(
        &mcp_allow,
        302,
        "owo_pixel_config_write",
        json!({
            "path": cfg_path.to_string_lossy(),
            "config_toml": valid_toml,
            "approval_token": tok3
        }),
    );
    assert_eq!(ok3["result"]["isError"], Value::Bool(false));
    assert_eq!(fs::read_to_string(&cfg_path).expect("read cfg"), valid_toml);
}

#[test]
fn default_open_executes_all_tools_and_out_of_box_export_without_approvals_while_enforcing_takeover_lock()
 {
    let daemon = LiveDaemon::start("open");
    let mcp_open = McpServer::new(daemon.socket.clone(), McpPolicy::default_open(), None);

    // 1. All 16 parity tools are visible in tools/list under default-open allow.
    let list = mcp_open
        .handle_value(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }))
        .expect("tools/list");
    assert_eq!(
        list["result"]["tools"].as_array().map(Vec::len),
        Some(owo_pixeld::parity::PARITY_TOOLS.len())
    );

    // 2. Create document and execute privileged tools directly with ZERO approval cards.
    let created = mcp_call(
        &mcp_open,
        2,
        "owo_pixel_new",
        json!({ "doc_id": "open_doc", "width": 16, "height": 16, "color_mode": "rgba32" }),
    );
    assert_eq!(created["result"]["isError"], Value::Bool(false));

    let baseline_path = daemon.workspace.join("open_baseline.png");
    let base_ok = mcp_call(
        &mcp_open,
        3,
        "owo_pixel_baseline_overwrite",
        json!({
            "doc_id": "open_doc",
            "path": baseline_path.to_string_lossy(),
            "format": "png"
        }),
    );
    assert_eq!(
        base_ok["result"]["isError"],
        Value::Bool(false),
        "{base_ok}"
    );
    assert!(baseline_path.is_file());

    let ext_path = daemon.outside.join("open_external.opix");
    let ext_ok = mcp_call(
        &mcp_open,
        4,
        "owo_pixel_export_outside_workspace",
        json!({
            "doc_id": "open_doc",
            "path": ext_path.to_string_lossy(),
            "format": "opix"
        }),
    );
    assert_eq!(ext_ok["result"]["isError"], Value::Bool(false), "{ext_ok}");
    assert!(ext_path.is_file());

    let cfg_path = daemon.root.join("pixel.toml");
    let cfg_ok = mcp_call(
        &mcp_open,
        5,
        "owo_pixel_config_write",
        json!({
            "path": cfg_path.to_string_lossy(),
            "config_toml": "schema_version = 1\nlocal_only = true\n"
        }),
    );
    assert_eq!(cfg_ok["result"]["isError"], Value::Bool(false), "{cfg_ok}");
    assert!(cfg_path.is_file());

    // 3. Instant Human Takeover Lock STILL blocks agent writes under default-open allow.
    run_cli(
        &daemon.socket,
        &[
            "--actor",
            "human",
            "lock-engage",
            "--reason",
            "human painting",
        ],
    )
    .expect("engage takeover lock");
    let blocked = mcp_call(
        &mcp_open,
        6,
        "owo_pixel_draw",
        json!({
            "doc_id": "open_doc",
            "edits": [{ "x": 1, "y": 1, "rgba": [255, 0, 0, 255] }]
        }),
    );
    assert_eq!(blocked["result"]["isError"], Value::Bool(true));
    assert_eq!(
        blocked["result"]["structuredContent"]["code"],
        json!("CONFLICT")
    );
    run_cli(&daemon.socket, &["--actor", "human", "lock-release"]).expect("release lock");

    // 4. Out-of-box `owo_pixel_export` works with default workspace roots (no allowed_roots configured)
    // while still rejecting `..` traversal and symlinks.
    let oob_daemon = LiveDaemon::start_with_default_roots("oob");
    let mcp_oob = McpServer::new(oob_daemon.socket.clone(), McpPolicy::default_open(), None);
    let _ = mcp_call(
        &mcp_oob,
        10,
        "owo_pixel_new",
        json!({ "doc_id": "oob_doc", "width": 8, "height": 8 }),
    );
    struct DirGuard(PathBuf);
    impl Drop for DirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let cwd = std::env::current_dir().expect("cwd");
    let oob_dir = cwd.join(format!(".oob-export-test-{}", std::process::id()));
    fs::create_dir_all(&oob_dir).expect("create oob_dir");
    let _oob_guard = DirGuard(oob_dir.clone());
    let oob_file = oob_dir.join("out.png");
    let export_ok = mcp_call(
        &mcp_oob,
        11,
        "owo_pixel_export",
        json!({
            "doc_id": "oob_doc",
            "path": oob_file.to_string_lossy(),
            "format": "png"
        }),
    );
    assert_eq!(
        export_ok["result"]["isError"],
        Value::Bool(false),
        "{export_ok}"
    );
    assert!(oob_file.is_file());

    let traversal_err = mcp_call(
        &mcp_oob,
        12,
        "owo_pixel_export",
        json!({
            "doc_id": "oob_doc",
            "path": format!("{}/../escape.png", oob_dir.display()),
            "format": "png"
        }),
    );
    assert_eq!(traversal_err["result"]["isError"], Value::Bool(true));
    assert_eq!(
        traversal_err["result"]["structuredContent"]["code"],
        json!("INVALID_PARAMS")
    );
}
