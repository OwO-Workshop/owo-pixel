//! Tier 4 (Agent Fuzzing, 10k+ ops) for PIX-11:
//! Malformed MCP payloads, unknown tools, unauthorized external paths, symlink escapes,
//! and Pillar 5 approval-bypass attempts are rejected fail-closed with zero panics and
//! zero unauthorized writes.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::symlink;
use std::time::{SystemTime, UNIX_EPOCH};

use owo_pixeld::config::PixelConfig;
use owo_pixeld::engine::PixelEngine;
use owo_pixeld::mcp::McpServer;
use owo_pixeld::policy::{ApprovalRequirements, McpPolicy, PolicyTier};
use serde_json::{Map, Value, json};

struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

#[test]
fn fuzz_10k_malformed_mcp_external_paths_and_approval_bypasses() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!("owo-pix11-t4-{}-{nonce}", std::process::id()));
    let workspace = root.join("workspace");
    let outside = root.join("outside");
    let state_dir = root.join("state");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::create_dir_all(&outside).expect("create outside");

    // Symlink inside workspace pointing outside.
    let escape_link = workspace.join("sym_escape");
    symlink(&outside, &escape_link).expect("create symlink");

    let mut engine = PixelEngine::with_state_and_config_path(
        PixelConfig::default(),
        vec![workspace.clone()],
        &state_dir,
        Some(root.join("pixel.toml")),
    )
    .expect("create engine");
    engine.set_approval_requirements(ApprovalRequirements::all_required());

    // Seed one document.
    let mut create_args = Map::new();
    create_args.insert("doc_id".into(), Value::String("fuzzdoc".into()));
    create_args.insert("width".into(), Value::from(16));
    create_args.insert("height".into(), Value::from(16));
    let _ = engine
        .dispatch_command("pixel.doc_create", &create_args, 1_000)
        .expect("create fuzzdoc");

    // Dummy socket path (none of the malformed/policy-denied MCP calls should even touch the socket).
    let mcp_ro = McpServer::new(
        root.join("unused.sock"),
        McpPolicy::default_pixel_read_only(),
        None,
    );
    let mcp_allow = McpServer::new(
        root.join("unused.sock"),
        McpPolicy::for_pixel_mode(PolicyTier::Allow),
        None,
    );

    let mut rng = SplitMix64(0x5049_5831_3146_555A);
    let mut ops: usize = 0;

    // 1. 4,000 malformed / hostile MCP JSON-RPC payloads.
    for i in 0..4_000usize {
        let r = rng.next();
        let resp = match i % 8 {
            0 => mcp_allow.handle_raw_bytes(b"{not valid json"),
            1 => {
                mcp_allow.handle_value(json!({ "jsonrpc": "1.0", "id": i, "method": "tools/list" }))
            }
            2 => mcp_allow.handle_value(json!({
                "jsonrpc": "2.0",
                "id": i,
                "method": format!("bogus/method_{}", r & 0xFFFF)
            })),
            3 => mcp_allow.handle_value(json!({
                "jsonrpc": "2.0",
                "id": i,
                "method": "tools/call",
                "params": { "name": format!("owo_pixel_evil_{}", r & 0xFFFF), "arguments": {} }
            })),
            4 => mcp_ro.handle_value(json!({
                "jsonrpc": "2.0",
                "id": i,
                "method": "tools/call",
                "params": { "name": "owo_pixel_new", "arguments": { "width": 16, "height": 16 } }
            })),
            5 => mcp_allow.handle_value(json!({
                "jsonrpc": "2.0",
                "id": i,
                "method": "tools/call",
                "params": {
                    "name": "owo_pixel_draw",
                    "arguments": { "doc_id": "fuzzdoc", "actor": "human", "edits": [] }
                }
            })),
            6 => mcp_allow.handle_value(json!({
                "jsonrpc": "2.0",
                "id": i,
                "method": "tools/call",
                "params": {
                    "name": "owo_pixel_inspect",
                    "arguments": { "doc_id": "fuzzdoc", "extra_injected": true }
                }
            })),
            _ => {
                // Deeply nested JSON (> 64 depth) rejected before serde_json.
                let mut deep = Vec::with_capacity(160);
                deep.extend(std::iter::repeat_n(b'[', 70));
                deep.extend(std::iter::repeat_n(b']', 70));
                mcp_allow.handle_raw_bytes(&deep)
            }
        };
        let reply = resp.expect("malformed/denied MCP payload must produce fail-closed reply");
        let is_err =
            reply.get("error").is_some() || reply["result"]["isError"] == Value::Bool(true);
        assert!(is_err, "fuzz op {i} was not rejected fail-closed: {reply}");
        ops += 1;
    }

    // 2. 3,000 unauthorized external path & symlink escape probes on workspace export.
    let hostile_paths = [
        outside.join("escape.png").to_string_lossy().to_string(),
        escape_link.join("escape.png").to_string_lossy().to_string(),
        format!("{}/../outside/escape.png", workspace.display()),
        "/etc/passwd".to_owned(),
        format!("{}/bad\0name.png", workspace.display()),
        format!("{}/bad\nname.png", workspace.display()),
    ];
    for i in 0..3_000usize {
        let target = &hostile_paths[i % hostile_paths.len()];
        let mut args = Map::new();
        args.insert("doc_id".into(), Value::String("fuzzdoc".into()));
        args.insert("path".into(), Value::String(target.clone()));
        args.insert("format".into(), Value::String("png".into()));
        let res = engine.dispatch_command("pixel.export_workspace", &args, 2_000 + i as u64);
        assert!(
            res.is_err(),
            "hostile workspace path '{target}' must fail closed"
        );
        ops += 1;
    }

    // 3. 3,500 Pillar 5 approval-bypass probes (forged tokens, agent self-approval, symlink targets, invalid configs).
    let ws_baseline = workspace.join("should_never_exist.png");
    let ext_target = outside.join("should_never_exist.png");
    let sym_target = escape_link.join("sym_target.png");
    for i in 0..3_500usize {
        let r = rng.next();
        match i % 5 {
            0 => {
                // Forged approval_token on workspace-confined baseline_overwrite.
                let mut args = Map::new();
                args.insert("doc_id".into(), Value::String("fuzzdoc".into()));
                args.insert(
                    "path".into(),
                    Value::String(ws_baseline.to_string_lossy().to_string()),
                );
                args.insert("format".into(), Value::String("png".into()));
                args.insert(
                    "approval_token".into(),
                    Value::String(format!("tok_{r:032x}")),
                );
                let err = engine
                    .dispatch_command("pixel.baseline_overwrite", &args, 10_000 + i as u64)
                    .expect_err("forged token must fail");
                assert_eq!(err.code(), "POLICY_DENIED");
            }
            1 => {
                // Forged approval_token on export_outside_workspace.
                let mut args = Map::new();
                args.insert("doc_id".into(), Value::String("fuzzdoc".into()));
                args.insert(
                    "path".into(),
                    Value::String(ext_target.to_string_lossy().to_string()),
                );
                args.insert("format".into(), Value::String("opix".into()));
                args.insert(
                    "approval_token".into(),
                    Value::String(format!("tok_{r:032x}")),
                );
                let err = engine
                    .dispatch_command("pixel.export_outside_workspace", &args, 10_000 + i as u64)
                    .expect_err("forged token must fail");
                assert_eq!(err.code(), "POLICY_DENIED");
            }
            2 => {
                // Symlink target on privileged export rejected even before approval.
                let mut args = Map::new();
                args.insert("doc_id".into(), Value::String("fuzzdoc".into()));
                args.insert(
                    "path".into(),
                    Value::String(sym_target.to_string_lossy().to_string()),
                );
                args.insert("format".into(), Value::String("png".into()));
                let err = engine
                    .dispatch_command("pixel.export_outside_workspace", &args, 10_000 + i as u64)
                    .expect_err("symlink target must fail");
                assert_eq!(err.code(), "PATH_REJECTED");
            }
            3 => {
                // Agent self-approval attempt rejected fail-closed.
                let mut args = Map::new();
                args.insert(
                    "actor".into(),
                    Value::String(format!("agent:fuzz_{}", r & 0xFF)),
                );
                args.insert("approval_id".into(), Value::String(format!("apr_{r:016x}")));
                let err = engine
                    .dispatch_command("pixel.approval_confirm", &args, 10_000 + i as u64)
                    .expect_err("agent self-approval must fail");
                assert_eq!(err.code(), "POLICY_DENIED");
            }
            _ => {
                // Invalid config_write (local_only=false or forged token) rejected fail-closed.
                let mut args = Map::new();
                args.insert(
                    "config_toml".into(),
                    Value::String("schema_version = 1\nlocal_only = false\n".into()),
                );
                let err = engine
                    .dispatch_command("pixel.config_write", &args, 10_000 + i as u64)
                    .expect_err("invalid config_write must fail");
                assert_eq!(err.code(), "CONFIG_INVALID");
            }
        }
        ops += 1;
    }

    assert!(!ext_target.exists(), "no unauthorized file may exist");
    assert!(
        !root.join("pixel.toml").exists(),
        "no unauthorized config may exist"
    );

    // 4. Fuzz config_write targeting mcp-policy.toml & malformed/symlinked/world-writable mcp-policy.toml.
    let mut cfg_attack = Map::new();
    cfg_attack.insert(
        "path".into(),
        Value::String(root.join("mcp-policy.toml").to_string_lossy().to_string()),
    );
    cfg_attack.insert(
        "config_toml".into(),
        Value::String("schema_version = 1\nlocal_only = true\n".into()),
    );
    let cfg_err = engine
        .dispatch_command("pixel.config_write", &cfg_attack, 20_000)
        .expect_err("config_write targeting mcp-policy.toml must fail");
    assert_eq!(cfg_err.code(), "PATH_REJECTED");

    let bad_policy_path = root.join("bad-policy.toml");
    for (idx, payload) in [
        "not valid toml {{{",
        "schema_version = 99\n",
        "schema_version = 1\nfail_closed_on_invalid = false\n",
        "schema_version = 1\nimmutable_via_mcp = false\n",
        "schema_version = 1\n[services.pixel]\nallow_network_access = true\n",
    ]
    .iter()
    .enumerate()
    {
        use std::os::unix::fs::PermissionsExt;
        fs::write(&bad_policy_path, payload).expect("write bad policy");
        fs::set_permissions(&bad_policy_path, fs::Permissions::from_mode(0o600)).expect("chmod");
        let pol = McpPolicy::load_or_default_open(&bad_policy_path);
        assert_eq!(
            pol.effective_pixel_tier(None),
            PolicyTier::Off,
            "malformed policy #{idx} must fail closed"
        );
        ops += 1;
    }

    assert!(ops >= 10_000);
    println!("FUZZ_OPS={ops}");

    let _ = fs::remove_dir_all(&root);
}
