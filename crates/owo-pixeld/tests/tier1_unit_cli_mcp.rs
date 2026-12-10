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
use owo_pixeld::policy::{ApprovalRequirements, McpPolicy, PolicyDecision, PolicyTier};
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

    let expected_read_only = [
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
    let expected_write = [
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
        assert!(
            !spec.requires_approval,
            "Micro-Approval Cards are opt-in under Start-Free Default"
        );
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

    // Default-open policy allows Read-Only, Workspace Write, AND PromptUser with zero approval prompts.
    let open = McpPolicy::default_open();
    assert_eq!(open.effective_pixel_tier(None), PolicyTier::Allow);
    assert_eq!(
        open.approval_requirements(None),
        ApprovalRequirements::default()
    );
    for spec in PARITY_TOOLS {
        assert_eq!(
            open.evaluate_tool(spec.mcp_tool, None),
            PolicyDecision::Allow,
            "default_open must allow {}",
            spec.mcp_tool
        );
    }

    // Minimal `schema_version = 1` TOML resolves to default-open Allow.
    let minimal = McpPolicy::parse_toml_strict("schema_version = 1\n").expect("minimal policy");
    assert_eq!(minimal.effective_pixel_tier(None), PolicyTier::Allow);
    assert_eq!(
        minimal.evaluate_tool("owo_pixel_config_write", None),
        PolicyDecision::Allow
    );

    // Explicit opt-in `allow_unapproved_* = false` requires approval only for that action.
    let opt_in_toml = r#"
schema_version = 1
default_action = "allow"
[services.pixel]
mode = "allow"
allow_unapproved_baseline_overwrite = false
allow_unapproved_outside_workspace_export = true
allow_unapproved_config_write = false
"#;
    let opt_in = McpPolicy::parse_toml_strict(opt_in_toml).expect("opt-in policy");
    assert_eq!(
        opt_in.approval_requirements(None),
        ApprovalRequirements {
            baseline_overwrite: true,
            export_outside_workspace: false,
            config_write: true,
        }
    );
    assert!(matches!(
        opt_in.evaluate_tool("owo_pixel_baseline_overwrite", None),
        PolicyDecision::RequireApproval {
            reason: "policy_opt_in_prompt_user"
        }
    ));
    assert_eq!(
        opt_in.evaluate_tool("owo_pixel_export_outside_workspace", None),
        PolicyDecision::Allow
    );
    assert!(matches!(
        opt_in.evaluate_tool("owo_pixel_config_write", None),
        PolicyDecision::RequireApproval {
            reason: "policy_opt_in_prompt_user"
        }
    ));

    // `mode = "prompt-user"` stages approval for WorkspaceWrite and PromptUser tools.
    let prompt_user = McpPolicy::for_pixel_mode(PolicyTier::PromptUser);
    assert_eq!(
        prompt_user.approval_requirements(None),
        ApprovalRequirements::all_required()
    );
    assert_eq!(
        prompt_user.evaluate_tool("owo_pixel_inspect", None),
        PolicyDecision::Allow
    );
    assert!(matches!(
        prompt_user.evaluate_tool("owo_pixel_draw", None),
        PolicyDecision::RequireApproval {
            reason: "policy_prompt_user"
        }
    ));

    // `mode = "deny"` alias maps to PolicyTier::Off.
    let deny_pol = McpPolicy::parse_toml_strict(
        "schema_version = 1\ndefault_action = \"deny\"\n[services.pixel]\nmode = \"deny\"\n",
    )
    .expect("deny alias");
    assert_eq!(deny_pol.effective_pixel_tier(None), PolicyTier::Off);

    // Fail-closed TOML violations still degrade to Off.
    let bad_policies = [
        "schema_version = 2\ndefault_action = \"off\"\n",
        "schema_version = 1\ndefault_action = \"off\"\nfail_closed_on_invalid = false\n",
        "schema_version = 1\ndefault_action = \"off\"\nimmutable_via_mcp = false\n",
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

    // Missing vs corrupt/symlink/mode-0644/oversized `load_or_default_open` & `load_fail_closed`.
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = temp_test_dir("perms");

        // Absent file -> default_open() under load_or_default_open, Off under load_fail_closed.
        let missing_path = dir.join("absent-mcp-policy.toml");
        let missing_open = McpPolicy::load_or_default_open(&missing_path);
        assert_eq!(missing_open.effective_pixel_tier(None), PolicyTier::Allow);
        assert!(missing_open.degraded_reason.is_none());
        let missing_closed = McpPolicy::load_fail_closed(&missing_path);
        assert_eq!(missing_closed.effective_pixel_tier(None), PolicyTier::Off);

        // Existing valid file with mode 0644 fails closed to Off even under load_or_default_open!
        let pol_path = dir.join("mcp-policy.toml");
        fs::write(
            &pol_path,
            "schema_version = 1\ndefault_action = \"off\"\n[services.pixel]\nmode = \"allow\"\n",
        )
        .expect("write policy");
        fs::set_permissions(&pol_path, fs::Permissions::from_mode(0o644)).expect("chmod 0644");
        assert_eq!(
            McpPolicy::load_fail_closed(&pol_path).effective_pixel_tier(None),
            PolicyTier::Off
        );
        assert_eq!(
            McpPolicy::load_or_default_open(&pol_path).effective_pixel_tier(None),
            PolicyTier::Off
        );

        // Existing valid file with mode 0600 loads as Allow.
        fs::set_permissions(&pol_path, fs::Permissions::from_mode(0o600)).expect("chmod 0600");
        assert_eq!(
            McpPolicy::load_fail_closed(&pol_path).effective_pixel_tier(None),
            PolicyTier::Allow
        );
        assert_eq!(
            McpPolicy::load_or_default_open(&pol_path).effective_pixel_tier(None),
            PolicyTier::Allow
        );

        // Symlinked policy file (and dangling symlink) fails closed to Off via O_NOFOLLOW!
        let sym_path = dir.join("sym-policy.toml");
        symlink(&pol_path, &sym_path).expect("symlink");
        assert_eq!(
            McpPolicy::load_or_default_open(&sym_path).effective_pixel_tier(None),
            PolicyTier::Off
        );
        let dangling_sym = dir.join("dangling-policy.toml");
        symlink(dir.join("nonexistent-target.toml"), &dangling_sym).expect("dangling symlink");
        assert_eq!(
            McpPolicy::load_or_default_open(&dangling_sym).effective_pixel_tier(None),
            PolicyTier::Off
        );

        // Corrupt existing file fails closed to Off!
        let corrupt_path = dir.join("corrupt.toml");
        fs::write(&corrupt_path, "not valid toml {{{").expect("write corrupt");
        fs::set_permissions(&corrupt_path, fs::Permissions::from_mode(0o600)).expect("chmod 0600");
        assert_eq!(
            McpPolicy::load_or_default_open(&corrupt_path).effective_pixel_tier(None),
            PolicyTier::Off
        );

        // Oversized (> 64 KiB) existing file fails closed to Off!
        let oversized_path = dir.join("oversized.toml");
        let mut oversized = String::from("schema_version = 1\n# ");
        oversized.push_str(&"x".repeat(owo_pixeld::policy::MAX_POLICY_FILE_BYTES + 16));
        fs::write(&oversized_path, oversized).expect("write oversized");
        fs::set_permissions(&oversized_path, fs::Permissions::from_mode(0o600))
            .expect("chmod 0600");
        assert_eq!(
            McpPolicy::load_or_default_open(&oversized_path).effective_pixel_tier(None),
            PolicyTier::Off
        );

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
