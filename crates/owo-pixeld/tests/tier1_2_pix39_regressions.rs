//! Tier 1 (Unit) & Tier 2 (Integration) regression tests for Issue #39:
//! - Finding 1: MCP `services.pixel.mode = "prompt-user"` staging & approval flow for WorkspaceWrite tools
//! - Finding 2: `pixel.config_write` preserving active Instant Human Takeover Lock & clearing removed `allowed_roots`
//! - Finding 3: `pixel.noise_generate` honoring `dither` / `clut_bits` & `list-presets` scope clarity
//! - Finding 6: CLI global `--actor` on all 4 `ReadOnly` subcommands & daemon `--config` target

#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use owo_pixeld::cli::{execute_cli, parse_cli_invocation};
use owo_pixeld::config::PixelConfig;
use owo_pixeld::control::{DaemonOptions, DaemonServer};
use owo_pixeld::engine::PixelEngine;
use owo_pixeld::mcp::McpServer;
use owo_pixeld::policy::{ApprovalRequirements, McpPolicy, PolicyTier};
use serde_json::{Map, Value, json};

fn args(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

fn temp_dir(tag: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("p39-{tag}-{}-{nonce:x}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp dir");
    fs::canonicalize(&dir).expect("canonicalize temp dir")
}

fn map_from(v: Value) -> Map<String, Value> {
    v.as_object().expect("json object").clone()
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
fn cli_global_actor_accepted_on_all_four_read_only_subcommands() {
    let cases: &[&[&str]] = &[
        &["--actor", "human", "inspect", "--doc-id", "d1"],
        &[
            "--actor",
            "agent:tester",
            "read-region",
            "--doc-id",
            "d1",
            "--x",
            "0",
            "--y",
            "0",
            "--w",
            "4",
            "--h",
            "4",
        ],
        &["--actor", "human", "list-presets"],
        &[
            "--actor",
            "agent:tester",
            "render-preview",
            "--doc-id",
            "d1",
        ],
        &["list-presets", "--actor", "human"],
    ];
    for case in cases {
        let inv = parse_cli_invocation(&args(case))
            .unwrap_or_else(|e| panic!("expected ReadOnly CLI {case:?} to succeed, got {e}"));
        assert!(
            !inv.arguments.contains_key("actor"),
            "ReadOnly invocation {case:?} must not leak actor into ReadOnly schema args"
        );
    }
}

#[test]
fn config_write_preserves_active_takeover_lock_and_clears_removed_allowed_roots() {
    let dir = temp_dir("cfg-write");
    let ws = dir.join("ws");
    let state_dir = dir.join("state");
    fs::create_dir_all(&ws).expect("ws");
    let cfg_path = dir.join("pixel.toml");

    let mut cfg = PixelConfig::default();
    cfg.export.allowed_roots = Some(vec![ws.to_string_lossy().to_string()]);
    let mut engine = PixelEngine::with_state_and_config_path(
        cfg,
        vec![ws.clone()],
        &state_dir,
        Some(cfg_path.clone()),
    )
    .expect("engine");
    engine.set_approval_requirements(ApprovalRequirements::all_required());

    // Engage Instant Human Takeover Lock.
    engine
        .dispatch_command(
            "pixel.lock_engage",
            &map_from(json!({ "actor": "human", "reason": "human painting" })),
            1_000,
        )
        .expect("engage lock");
    assert!(engine.takeover_snapshot().active);

    // Agent config_write must fail closed while lock is active.
    let agent_err = engine
        .dispatch_command(
            "pixel.config_write",
            &map_from(json!({
                "actor": "agent:mcp",
                "config_toml": "schema_version = 1\nlocal_only = true\n"
            })),
            1_500,
        )
        .expect_err("agent config_write must be blocked by active human lock");
    assert_eq!(agent_err.code(), "HUMAN_TAKEOVER_ACTIVE");

    // Human writes pixel.toml removing export.allowed_roots and updating idle_release_secs.
    let new_toml =
        "schema_version = 1\nlocal_only = true\n[takeover_lock]\nidle_release_secs = 120\n";
    let stage_err = engine
        .dispatch_command(
            "pixel.config_write",
            &map_from(json!({
                "actor": "human",
                "config_toml": new_toml
            })),
            2_000,
        )
        .expect_err("must stage approval");
    let approval_id = match stage_err {
        owo_pixeld::error::DaemonError::ApprovalRequired { approval_id, .. } => approval_id,
        other => panic!("expected ApprovalRequired, got {other:?}"),
    };
    let (confirm_val, _) = engine
        .dispatch_command(
            "pixel.approval_confirm",
            &map_from(json!({ "actor": "human", "approval_id": approval_id })),
            2_100,
        )
        .expect("confirm");
    let token = confirm_val["approval_token"]
        .as_str()
        .expect("token")
        .to_owned();

    let (written, _) = engine
        .dispatch_command(
            "pixel.config_write",
            &map_from(json!({
                "actor": "human",
                "config_toml": new_toml,
                "approval_token": token
            })),
            2_200,
        )
        .expect("config_write succeeds");
    assert_eq!(written["path"], json!(cfg_path.to_string_lossy()));

    // 1. Active human takeover lock MUST still be active, with updated idle_release_secs = 120!
    let snap = engine.takeover_snapshot();
    assert!(
        snap.active,
        "config_write must preserve active Instant Human Takeover Lock"
    );
    assert_eq!(snap.idle_release_secs, 120);

    // 2. Removed export.allowed_roots MUST no longer permit workspace export to old `ws`!
    engine
        .dispatch_command(
            "pixel.doc_create",
            &map_from(json!({ "actor": "human", "doc_id": "d1", "width": 16, "height": 16 })),
            2_300,
        )
        .expect("doc_create");
    let export_err = engine
        .dispatch_command(
            "pixel.export_workspace",
            &map_from(json!({
                "actor": "human",
                "doc_id": "d1",
                "path": ws.join("out.png").to_string_lossy(),
                "format": "png"
            })),
            2_400,
        )
        .expect_err("export to removed allowed_root must fail closed");
    assert_eq!(export_err.code(), "PATH_REJECTED");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn noise_generate_honors_dither_and_clut_bits_and_preset_list_scopes() {
    let mut engine = PixelEngine::new(PixelConfig::default(), vec![]).expect("engine");
    engine
        .dispatch_command(
            "pixel.doc_create",
            &map_from(json!({
                "actor": "human",
                "doc_id": "rgba_doc",
                "width": 16,
                "height": 16,
                "color_mode": "rgba32"
            })),
            1_000,
        )
        .expect("create rgba doc");

    // Generate with dither=none vs dither=bayer8x8 and clut_bits=4 on rgba32 doc.
    engine
        .dispatch_command(
            "pixel.noise_generate",
            &map_from(json!({
                "actor": "human",
                "doc_id": "rgba_doc",
                "preset": "rock",
                "seed": 42,
                "dither": "none",
                "clut_bits": 4
            })),
            1_100,
        )
        .expect("noise_generate dither=none clut_bits=4");
    let (reg_none, _) = engine
        .dispatch_command(
            "pixel.read_region",
            &map_from(json!({ "doc_id": "rgba_doc", "x": 0, "y": 0, "w": 16, "h": 16 })),
            1_150,
        )
        .expect("read_region none");
    let hash_none = reg_none["region_blake3"].as_str().expect("h1").to_owned();

    engine
        .dispatch_command(
            "pixel.noise_generate",
            &map_from(json!({
                "actor": "human",
                "doc_id": "rgba_doc",
                "preset": "rock",
                "seed": 42,
                "dither": "bayer8x8",
                "clut_bits": 4
            })),
            1_200,
        )
        .expect("noise_generate dither=bayer8x8 clut_bits=4");
    let (reg_bayer8, _) = engine
        .dispatch_command(
            "pixel.read_region",
            &map_from(json!({ "doc_id": "rgba_doc", "x": 0, "y": 0, "w": 16, "h": 16 })),
            1_250,
        )
        .expect("read_region bayer8");
    let hash_bayer8 = reg_bayer8["region_blake3"].as_str().expect("h2").to_owned();

    assert_ne!(
        hash_none, hash_bayer8,
        "dither='none' vs dither='bayer8x8' with clut_bits=4 must produce distinct output"
    );

    // Schema must accept dither and clut_bits via CLI parser too.
    let inv = parse_cli_invocation(&args(&[
        "procgen",
        "--doc-id",
        "rgba_doc",
        "--preset",
        "rock",
        "--seed",
        "42",
        "--dither",
        "bayer8x8",
        "--clut-bits",
        "4",
    ]))
    .expect("CLI procgen accepts --dither and --clut-bits");
    assert_eq!(inv.arguments["dither"], json!("bayer8x8"));
    assert_eq!(inv.arguments["clut_bits"], json!(4));

    // list-presets exposes clear preset_scopes and procgen_biomes.
    let (presets, _) = engine
        .dispatch_command("pixel.preset_list", &Map::new(), 1_300)
        .expect("preset_list");
    assert_eq!(presets["preset_scopes"]["biomes"], json!("procgen"));
    assert_eq!(presets["procgen_biomes"], presets["biomes"]);
    assert_eq!(
        presets["preset_scopes"]["clut_presets"],
        json!("canvas_template")
    );

    // Indexed4 + clut_bits=8 must fail closed with INVALID_PARAMS.
    engine
        .dispatch_command(
            "pixel.doc_create",
            &map_from(json!({
                "actor": "human",
                "doc_id": "i4_doc",
                "width": 16,
                "height": 16,
                "color_mode": "indexed4"
            })),
            1_400,
        )
        .expect("create i4 doc");
    let err_i4 = engine
        .dispatch_command(
            "pixel.noise_generate",
            &map_from(json!({
                "actor": "human",
                "doc_id": "i4_doc",
                "preset": "rock",
                "seed": 1,
                "clut_bits": 8
            })),
            1_450,
        )
        .expect_err("clut_bits=8 on indexed4 must fail closed");
    assert_eq!(err_i4.code(), "INVALID_PARAMS");

    // Indexed8 + clut_bits=4 adapts cleanly; Rgba32 + clut_bits=8 adapts cleanly.
    engine
        .dispatch_command(
            "pixel.doc_create",
            &map_from(json!({
                "actor": "human",
                "doc_id": "i8_doc",
                "width": 16,
                "height": 16,
                "color_mode": "indexed8"
            })),
            1_500,
        )
        .expect("create i8 doc");
    engine
        .dispatch_command(
            "pixel.noise_generate",
            &map_from(json!({
                "actor": "human",
                "doc_id": "i8_doc",
                "preset": "sand",
                "seed": 2,
                "clut_bits": 4
            })),
            1_550,
        )
        .expect("indexed8 + clut_bits=4 succeeds");
    engine
        .dispatch_command(
            "pixel.noise_generate",
            &map_from(json!({
                "actor": "human",
                "doc_id": "rgba_doc",
                "preset": "ice",
                "seed": 3,
                "clut_bits": 8
            })),
            1_600,
        )
        .expect("rgba32 + clut_bits=8 succeeds");
}

#[test]
fn approved_invoke_rejects_bad_scope_invalid_schema_and_stale_doc_revision() {
    let mut engine = PixelEngine::new(PixelConfig::default(), vec![]).expect("engine");
    engine
        .dispatch_command(
            "pixel.doc_create",
            &map_from(json!({ "actor": "human", "doc_id": "rev_doc", "width": 16, "height": 16 })),
            1_000,
        )
        .expect("create doc");

    // 1. Wrapping a ReadOnly or PromptUser tool must fail closed without staging a card.
    let ro_err = engine
        .dispatch_command(
            "pixel.approved_invoke",
            &map_from(json!({
                "command": "pixel.doc_inspect",
                "action": "inspect",
                "arguments": { "doc_id": "rev_doc" }
            })),
            1_100,
        )
        .expect_err("ReadOnly scope must be rejected");
    assert_eq!(ro_err.code(), "POLICY_DENIED");

    let cfg_dir = temp_dir("approved-invoke-pu");
    let pu_cfg_path = cfg_dir.join("pixel.toml");
    let pu_err = engine
        .dispatch_command(
            "pixel.approved_invoke",
            &map_from(json!({
                "command": "pixel.config_write",
                "action": "config_write",
                "arguments": {
                    "actor": "agent:mcp",
                    "path": pu_cfg_path.to_string_lossy(),
                    "config_toml": "schema_version = 1\n"
                }
            })),
            1_150,
        )
        .expect_err("PromptUser via approved_invoke must enforce Pillar 5 approval");
    assert_eq!(pu_err.code(), "APPROVAL_REQUIRED");
    let _ = fs::remove_dir_all(&cfg_dir);

    // 2. Schema-invalid arguments must fail closed BEFORE staging any ApprovalCard.
    let bad_schema = engine
        .dispatch_command(
            "pixel.approved_invoke",
            &map_from(json!({
                "command": "pixel.doc_create",
                "action": "new",
                "arguments": { "actor": "agent:mcp", "bogus_key": 1 }
            })),
            1_200,
        )
        .expect_err("invalid schema must fail before staging");
    assert_eq!(bad_schema.code(), "INVALID_PARAMS");
    let (list_val, _) = engine
        .dispatch_command("pixel.approval_list", &Map::new(), 1_250)
        .expect("list");
    // Only the 1 valid PromptUser card from step 1 exists; bad_schema staged zero cards.
    assert_eq!(list_val["approvals"].as_array().map(Vec::len), Some(1));

    // 3. Document revision mutation between staging and replay invalidates the approval token.
    let stage_err = engine
        .dispatch_command(
            "pixel.approved_invoke",
            &map_from(json!({
                "command": "pixel.layer_mutate",
                "action": "layer_op",
                "arguments": { "actor": "agent:mcp", "doc_id": "rev_doc", "op": "add", "name": "a" }
            })),
            1_300,
        )
        .expect_err("must stage card");
    let approval_id = match stage_err {
        owo_pixeld::error::DaemonError::ApprovalRequired {
            approval_id, card, ..
        } => {
            assert_eq!(card["diff_preview"]["op"], json!("add"));
            approval_id
        }
        other => panic!("expected ApprovalRequired, got {other:?}"),
    };
    let (conf, _) = engine
        .dispatch_command(
            "pixel.approval_confirm",
            &map_from(json!({ "actor": "human", "approval_id": approval_id })),
            1_350,
        )
        .expect("confirm");
    let token = conf["approval_token"].as_str().expect("token").to_owned();

    // Human mutates rev_doc before agent replays -> revision advances!
    engine
        .dispatch_command(
            "pixel.layer_mutate",
            &map_from(json!({ "actor": "human", "doc_id": "rev_doc", "op": "add", "name": "human_layer" })),
            1_400,
        )
        .expect("human mutate");

    let stale_err = engine
        .dispatch_command(
            "pixel.approved_invoke",
            &map_from(json!({
                "command": "pixel.layer_mutate",
                "action": "layer_op",
                "arguments": {
                    "actor": "agent:mcp",
                    "doc_id": "rev_doc",
                    "op": "add",
                    "name": "a",
                    "approval_token": token
                }
            })),
            1_450,
        )
        .expect_err("stale revision replay must fail closed");
    assert_eq!(stale_err.code(), "POLICY_DENIED");
}

#[test]
fn mcp_prompt_user_stages_and_executes_workspace_write_with_approval_token() {
    let dir = temp_dir("mcp-prompt-user");
    let ws = dir.join("ws");
    let state_dir = dir.join("state");
    fs::create_dir_all(&ws).expect("ws");
    let socket = dir.join("c.sock");

    let server = DaemonServer::bind(DaemonOptions {
        config: PixelConfig::default(),
        config_path: None,
        state_dir,
        control_socket_path: socket.clone(),
        owod_socket_path: None,
        allowed_roots_override: Some(vec![ws]),
        approval_requirements: ApprovalRequirements::all_required(),
    })
    .expect("bind");
    let state = server.state();
    let handle = thread::spawn(move || {
        let _ = server.serve();
    });
    thread::sleep(Duration::from_millis(20));

    let mcp_prompt = McpServer::new(
        socket.clone(),
        McpPolicy::for_pixel_mode(PolicyTier::PromptUser),
        None,
    );

    // 1. Unapproved WorkspaceWrite tool (`owo_pixel_new`) under prompt-user MUST stage an ApprovalCard!
    let staged = mcp_call(
        &mcp_prompt,
        1,
        "owo_pixel_new",
        json!({ "doc_id": "prompt_doc", "width": 16, "height": 16 }),
    );
    assert_eq!(staged["result"]["isError"], Value::Bool(true));
    assert_eq!(
        staged["result"]["structuredContent"]["code"],
        json!("APPROVAL_REQUIRED")
    );
    let approval_id = staged["result"]["structuredContent"]["details"]["approval_id"]
        .as_str()
        .expect("prompt-user WorkspaceWrite must stage an ApprovalCard with approval_id")
        .to_owned();

    // 2. Agent self-approval MUST fail closed.
    let self_apr = run_cli(
        &socket,
        &[
            "--actor",
            "agent:mcp",
            "approval-confirm",
            "--approval-id",
            &approval_id,
        ],
    );
    assert!(self_apr.is_err(), "agent self-approval must fail closed");

    // 3. Human confirms the card -> receives single-use token.
    let confirmed = run_cli(
        &socket,
        &[
            "--actor",
            "human",
            "approval-confirm",
            "--approval-id",
            &approval_id,
        ],
    )
    .expect("human confirms");
    let token = confirmed["approval_token"]
        .as_str()
        .expect("approval_token")
        .to_owned();

    // 4. Argument-swap attack with valid token MUST fail closed.
    let swap_err = mcp_call(
        &mcp_prompt,
        2,
        "owo_pixel_new",
        json!({
            "doc_id": "prompt_doc",
            "width": 32,
            "height": 32,
            "approval_token": token
        }),
    );
    assert_eq!(swap_err["result"]["isError"], Value::Bool(true));

    // 5. Exact replay with valid token SUCCEEDS!
    let ok = mcp_call(
        &mcp_prompt,
        3,
        "owo_pixel_new",
        json!({
            "doc_id": "prompt_doc",
            "width": 16,
            "height": 16,
            "approval_token": token
        }),
    );
    assert_eq!(
        ok["result"]["isError"],
        Value::Bool(false),
        "exact replay with human-approved token must succeed: {ok}"
    );
    assert_eq!(
        ok["result"]["structuredContent"]["doc_id"],
        json!("prompt_doc")
    );

    // 6. Second replay of consumed token MUST fail closed.
    let replay_err = mcp_call(
        &mcp_prompt,
        4,
        "owo_pixel_new",
        json!({
            "doc_id": "prompt_doc",
            "width": 16,
            "height": 16,
            "approval_token": token
        }),
    );
    assert_eq!(replay_err["result"]["isError"], Value::Bool(true));

    state.shutdown.store(true, Ordering::SeqCst);
    let _ = handle.join();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn daemon_honors_config_path_override_in_config_write() {
    let dir = temp_dir("cfg-override");
    let state_dir = dir.join("state");
    let socket = dir.join("c.sock");
    let custom_cfg = dir.join("pixel.toml");

    let server = DaemonServer::bind(DaemonOptions {
        config: PixelConfig::default(),
        config_path: Some(custom_cfg.clone()),
        state_dir,
        control_socket_path: socket.clone(),
        owod_socket_path: None,
        allowed_roots_override: None,
        approval_requirements: ApprovalRequirements::all_required(),
    })
    .expect("bind");
    let state = server.state();
    let handle = thread::spawn(move || {
        let _ = server.serve();
    });
    thread::sleep(Duration::from_millis(20));

    let toml_body = "schema_version = 1\nlocal_only = true\n[canvas]\nmax_width = 1024\n";
    let mcp_allow = McpServer::new(
        socket.clone(),
        McpPolicy::for_pixel_mode(PolicyTier::Allow),
        None,
    );

    // Call owo_pixel_config_write WITHOUT explicit `path` -> must target custom_cfg!
    let stage = mcp_call(
        &mcp_allow,
        10,
        "owo_pixel_config_write",
        json!({ "config_toml": toml_body }),
    );
    assert_eq!(stage["result"]["isError"], Value::Bool(true));
    assert_eq!(
        stage["result"]["structuredContent"]["code"],
        json!("APPROVAL_REQUIRED")
    );
    let approval_id = stage["result"]["structuredContent"]["details"]["approval_id"]
        .as_str()
        .expect("approval_id")
        .to_owned();
    let confirmed = run_cli(
        &socket,
        &[
            "--actor",
            "human",
            "approval-confirm",
            "--approval-id",
            &approval_id,
        ],
    )
    .expect("confirm");
    let token = confirmed["approval_token"]
        .as_str()
        .expect("token")
        .to_owned();

    let ok = mcp_call(
        &mcp_allow,
        11,
        "owo_pixel_config_write",
        json!({ "config_toml": toml_body, "approval_token": token }),
    );
    assert_eq!(ok["result"]["isError"], Value::Bool(false), "{ok}");
    assert_eq!(
        ok["result"]["structuredContent"]["path"],
        json!(custom_cfg.to_string_lossy())
    );
    assert_eq!(fs::read_to_string(&custom_cfg).expect("read"), toml_body);

    state.shutdown.store(true, Ordering::SeqCst);
    let _ = handle.join();
    let _ = fs::remove_dir_all(&dir);
}
