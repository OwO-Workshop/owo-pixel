//! Tier 1 (Unit, < 1 s) for PIX-11:
//! CLI arg parser & MCP JSON schema 1:1 parity table verification,
//! fail-closed `services.pixel` MCP policy evaluation, and Pillar 5 Micro-Approval Card lifecycle.

use std::fs;
use std::path::PathBuf;

use owo_pixel_core::ActorId;
use owo_pixeld::approvals::{APPROVAL_TTL_MS, ApprovalStatus, ApprovalStore};
use owo_pixeld::cli::parse_cli_invocation;
use owo_pixeld::parity::{
    PARITY_TOOLS, ToolTier, find_by_cli_subcommand, find_by_ctl_command, find_by_mcp_name,
    verify_parity_invariants,
};
use owo_pixeld::policy::{McpPolicy, PolicyDecision, PolicyTier};
use serde_json::{Map, Value, json};

fn args(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

fn temp_test_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "owo-pixel-pix11-t1-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

#[test]
fn parity_table_bijection_and_cli_mcp_schema_verification() {
    verify_parity_invariants().expect("parity table invariants must hold");

    let expected_read_only = ["inspect", "read_region", "list_presets", "render_preview"];
    let expected_write = [
        "new",
        "draw",
        "selection_op",
        "layer_op",
        "timeline_op",
        "palette_op",
        "procgen",
        "undo_redo",
        "export",
    ];
    let expected_prompt = [
        "baseline_overwrite",
        "export_outside_workspace",
        "config_write",
    ];

    assert_eq!(
        PARITY_TOOLS.len(),
        expected_read_only.len() + expected_write.len() + expected_prompt.len()
    );

    for id in expected_read_only {
        let mcp = format!("owo_pixel_{id}");
        let spec = find_by_mcp_name(&mcp).expect("read-only tool in parity table");
        assert_eq!(spec.tier, ToolTier::ReadOnly);
        assert!(!spec.requires_approval);
        assert_eq!(
            find_by_cli_subcommand(spec.cli_subcommand).map(|s| s.id),
            Some(id)
        );
        assert_eq!(find_by_cli_subcommand(id).map(|s| s.id), Some(id));
        assert_eq!(
            find_by_ctl_command(spec.ctl_command).map(|s| s.id),
            Some(id)
        );
    }

    for id in expected_write {
        let mcp = format!("owo_pixel_{id}");
        let spec = find_by_mcp_name(&mcp).expect("workspace-write tool in parity table");
        assert_eq!(spec.tier, ToolTier::WorkspaceWrite);
        assert!(!spec.requires_approval);
        assert_eq!(
            find_by_cli_subcommand(spec.cli_subcommand).map(|s| s.id),
            Some(id)
        );
        assert_eq!(find_by_cli_subcommand(id).map(|s| s.id), Some(id));
    }

    for id in expected_prompt {
        let mcp = format!("owo_pixel_{id}");
        let spec = find_by_mcp_name(&mcp).expect("prompt-user tool in parity table");
        assert_eq!(spec.tier, ToolTier::PromptUser);
        assert!(spec.requires_approval);
        assert_eq!(
            find_by_cli_subcommand(spec.cli_subcommand).map(|s| s.id),
            Some(id)
        );
    }

    // CLI parser round-trips for representative tools & rejects unknown/missing args.
    let inv = parse_cli_invocation(&args(&[
        "new",
        "--doc-id",
        "hero",
        "--width",
        "32",
        "--height",
        "32",
        "--color-mode",
        "indexed4",
    ]))
    .expect("parse new");
    assert_eq!(inv.ctl_command, "pixel.doc_create");
    assert_eq!(inv.parity_id, Some("new"));
    assert_eq!(inv.arguments.get("width"), Some(&json!(32)));

    let inv_region = parse_cli_invocation(&args(&[
        "read-region",
        "--doc-id",
        "hero",
        "--x",
        "0",
        "--y",
        "0",
        "--w",
        "4",
        "--h",
        "4",
    ]))
    .expect("parse read-region");
    assert_eq!(inv_region.ctl_command, "pixel.read_region");

    let inv_undo = parse_cli_invocation(&args(&["undo_redo", "--doc-id", "hero", "--op", "undo"]))
        .expect("parse snake_case undo_redo");
    assert_eq!(inv_undo.ctl_command, "pixel.undo_redo");

    // Unknown subcommand, unknown flag, and missing required arg fail closed.
    assert!(parse_cli_invocation(&args(&["nonexistent"])).is_err());
    assert!(parse_cli_invocation(&args(&["inspect", "--bogus", "1"])).is_err());
    assert!(parse_cli_invocation(&args(&["inspect"])).is_err());
    assert!(parse_cli_invocation(&args(&["--socket", "../escape.sock", "list-presets"])).is_err());
}

#[test]
fn mcp_policy_fail_closed_and_tier_enforcement() {
    // Default read-only policy allows Read-Only, blocks Workspace Write & PromptUser.
    let ro = McpPolicy::default_pixel_read_only();
    assert_eq!(
        ro.evaluate_tool("owo_pixel_inspect", None),
        PolicyDecision::Allow
    );
    assert_eq!(
        ro.evaluate_tool("owo_pixel_read_region", None),
        PolicyDecision::Allow
    );
    assert!(matches!(
        ro.evaluate_tool("owo_pixel_new", None),
        PolicyDecision::Deny {
            code: "POLICY_READ_ONLY",
            ..
        }
    ));
    assert!(matches!(
        ro.evaluate_tool("owo_pixel_baseline_overwrite", None),
        PolicyDecision::Deny {
            code: "POLICY_READ_ONLY",
            ..
        }
    ));
    assert!(matches!(
        ro.evaluate_tool("owo_pixel_unknown_tool", None),
        PolicyDecision::Deny {
            code: "UNKNOWN_TOOL",
            ..
        }
    ));

    // Allow policy allows Read-Only & Workspace Write, but STILL requires approval for PromptUser.
    let allow = McpPolicy::for_pixel_mode(PolicyTier::Allow);
    assert_eq!(
        allow.evaluate_tool("owo_pixel_draw", None),
        PolicyDecision::Allow
    );
    for privileged in [
        "owo_pixel_baseline_overwrite",
        "owo_pixel_export_outside_workspace",
        "owo_pixel_config_write",
    ] {
        assert!(matches!(
            allow.evaluate_tool(privileged, None),
            PolicyDecision::RequireApproval {
                reason: "pillar5_prompt_user_invariant"
            }
        ));
    }

    // Fail-closed TOML violations degrade to Off (including missing required default_action).
    let bad_policies = [
        "schema_version = 1\n[services.pixel]\nmode = \"allow\"\n",
        "schema_version = 2\ndefault_action = \"off\"\n",
        "schema_version = 1\ndefault_action = \"off\"\nfail_closed_on_invalid = false\n",
        "schema_version = 1\ndefault_action = \"off\"\nimmutable_via_mcp = false\n",
        "schema_version = 1\ndefault_action = \"off\"\n[services.pixel]\nmode = \"allow\"\nallow_unapproved_baseline_overwrite = true\n",
        "schema_version = 1\ndefault_action = \"off\"\n[services.pixel]\nmode = \"allow\"\nallow_unapproved_outside_workspace_export = true\n",
        "schema_version = 1\ndefault_action = \"off\"\n[services.pixel]\nmode = \"allow\"\nallow_unapproved_config_write = true\n",
        "schema_version = 1\ndefault_action = \"off\"\n[services.pixel]\nmode = \"allow\"\nallow_network_access = true\n",
        "not valid toml {{{",
    ];
    for raw in bad_policies {
        let pol = McpPolicy::parse_toml_fail_closed(raw);
        assert_eq!(pol.effective_pixel_tier(None), PolicyTier::Off);
        assert!(matches!(
            pol.evaluate_tool("owo_pixel_inspect", None),
            PolicyDecision::Deny {
                code: "POLICY_FAIL_CLOSED",
                ..
            }
        ));
    }

    // Profile denylist wins over allowlist.
    let prof_toml = r#"
schema_version = 1
default_action = "off"
[services.pixel]
mode = "allow"
[profiles.engine]
services = { pixel = "allow" }
tool_allowlist = ["owo_pixel_inspect", "owo_pixel_draw"]
tool_denylist = ["owo_pixel_draw"]
"#;
    let pol = McpPolicy::parse_toml_strict(prof_toml).expect("valid profile policy");
    assert_eq!(
        pol.evaluate_tool("owo_pixel_inspect", Some("engine")),
        PolicyDecision::Allow
    );
    assert!(matches!(
        pol.evaluate_tool("owo_pixel_draw", Some("engine")),
        PolicyDecision::Deny {
            code: "PROFILE_DENYLIST",
            ..
        }
    ));
    assert!(matches!(
        pol.evaluate_tool("owo_pixel_new", Some("engine")),
        PolicyDecision::Deny {
            code: "PROFILE_ALLOWLIST",
            ..
        }
    ));
    assert!(matches!(
        pol.evaluate_tool("owo_pixel_inspect", Some("nonexistent")),
        PolicyDecision::Deny {
            code: "UNKNOWN_PROFILE",
            ..
        }
    ));

    // World/group-readable policy file fails closed to Off on Unix.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_test_dir("perms");
        let pol_path = dir.join("mcp-policy.toml");
        fs::write(
            &pol_path,
            "schema_version = 1\ndefault_action = \"off\"\n[services.pixel]\nmode = \"allow\"\n",
        )
        .expect("write policy");
        fs::set_permissions(&pol_path, fs::Permissions::from_mode(0o644)).expect("chmod 0644");
        let degraded = McpPolicy::load_fail_closed(&pol_path);
        assert_eq!(degraded.effective_pixel_tier(None), PolicyTier::Off);

        fs::set_permissions(&pol_path, fs::Permissions::from_mode(0o600)).expect("chmod 0600");
        let ok = McpPolicy::load_fail_closed(&pol_path);
        assert_eq!(ok.effective_pixel_tier(None), PolicyTier::Allow);
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn micro_approval_card_lifecycle_and_bypass_rejection() {
    let mut store = ApprovalStore::in_memory();
    let mut req_args = Map::new();
    req_args.insert("doc_id".into(), Value::String("hero".into()));
    req_args.insert("path".into(), Value::String("/tmp/baseline.png".into()));

    let card = store
        .stage(
            "baseline_overwrite",
            &req_args,
            Some("content_hash_v1"),
            json!({ "path": "/tmp/baseline.png" }),
            "agent:mcp",
            1_000,
        )
        .expect("stage card");
    assert_eq!(card.status, ApprovalStatus::Pending);
    assert!(card.approval_token.is_none());

    // Agent self-approval MUST be rejected fail-closed.
    let agent = ActorId::agent("mcp").expect("agent actor");
    let err = store
        .confirm_human(&card.approval_id, &agent, 1_100)
        .expect_err("agent self-approval must fail");
    assert_eq!(err.code(), "POLICY_DENIED");

    // Human confirms -> issues CSPRNG-hardened single-use token.
    let approved = store
        .confirm_human(&card.approval_id, &ActorId::Human, 1_200)
        .expect("human confirm");
    assert_eq!(approved.status, ApprovalStatus::Approved);
    let token = approved.approval_token.expect("approval token");

    // Argument-swap bypass attempt MUST fail.
    let mut swapped_args = req_args.clone();
    swapped_args.insert("path".into(), Value::String("/etc/passwd".into()));
    assert_eq!(
        store
            .verify_and_consume(
                "baseline_overwrite",
                &swapped_args,
                Some("content_hash_v1"),
                &token,
                1_300,
            )
            .expect_err("argument swap must fail")
            .code(),
        "POLICY_DENIED"
    );

    // Content-TOCTOU bypass attempt (mutating pixels after approval) MUST fail.
    assert_eq!(
        store
            .verify_and_consume(
                "baseline_overwrite",
                &req_args,
                Some("content_hash_mutated_v2"),
                &token,
                1_300,
            )
            .expect_err("content mutation after approval must fail")
            .code(),
        "POLICY_DENIED"
    );

    // Wrong-action bypass attempt MUST fail.
    assert_eq!(
        store
            .verify_and_consume(
                "export_outside_workspace",
                &req_args,
                Some("content_hash_v1"),
                &token,
                1_300,
            )
            .expect_err("action swap must fail")
            .code(),
        "POLICY_DENIED"
    );

    // Exact match consumes token.
    let consumed = store
        .verify_and_consume(
            "baseline_overwrite",
            &req_args,
            Some("content_hash_v1"),
            &token,
            1_400,
        )
        .expect("exact match consumes");
    assert_eq!(consumed.status, ApprovalStatus::Consumed);

    // Replay of consumed token MUST fail.
    assert_eq!(
        store
            .verify_and_consume(
                "baseline_overwrite",
                &req_args,
                Some("content_hash_v1"),
                &token,
                1_500,
            )
            .expect_err("replay must fail")
            .code(),
        "POLICY_DENIED"
    );

    // Expired card cannot be consumed.
    let card2 = store
        .stage(
            "config_write",
            &req_args,
            Some("cfg_v1"),
            json!({}),
            "agent:mcp",
            2_000,
        )
        .expect("stage card 2");
    let approved2 = store
        .confirm_human(&card2.approval_id, &ActorId::Human, 2_100)
        .expect("confirm card 2");
    let tok2 = approved2.approval_token.expect("token 2");
    assert_eq!(
        store
            .verify_and_consume(
                "config_write",
                &req_args,
                Some("cfg_v1"),
                &tok2,
                2_000 + APPROVAL_TTL_MS + 1,
            )
            .expect_err("expired token must fail")
            .code(),
        "POLICY_DENIED"
    );
}
