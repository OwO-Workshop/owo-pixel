//! Tier 1 (Unit, < 1 s) verification for PIX-10 (`owo-pixeld`).
//! Covers: peer-auth token checks, Instant Human Takeover Lock transitions,
//! fail-closed `PixelConfig` validation, workspace path canonicalization, and framing bounds.

use std::fs;
use std::path::{Path, PathBuf};

use owo_pixel_core::ActorId;
use owo_pixeld::config::PixelConfig;
use owo_pixeld::error::DaemonError;
use owo_pixeld::paths::{ensure_state_dir, resolve_workspace_path, validate_safe_path_str};
use owo_pixeld::takeover::HumanTakeoverLock;

fn temp_dir(tag: &str) -> PathBuf {
    let base = Path::new("/Volumes/Tabletop/.tmp");
    let root = if base.is_dir() {
        base.to_path_buf()
    } else {
        std::env::temp_dir()
    };
    let dir = root.join(format!("owo-pixeld-t1-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn takeover_lock_state_transitions_and_agent_denial() {
    let mut lock = HumanTakeoverLock::new(30);
    let agent = ActorId::agent("mcp-agent-1").expect("valid agent id");

    // Initially unlocked: agent write allowed, agent release STILL denied.
    assert!(lock.check_write_allowed(&agent, 1_000).is_ok());
    assert!(matches!(
        lock.release(&agent, 1_000),
        Err(DaemonError::AgentLockReleaseDenied)
    ));
    assert!(matches!(
        lock.engage(&agent, 1_000, "spoof"),
        Err(DaemonError::AgentLockReleaseDenied)
    ));

    // Human engages lock.
    let st = lock
        .engage(&ActorId::Human, 2_000, "pointer_down")
        .expect("human engage");
    assert!(st.active);
    assert!(!st.allow_agent_release);
    assert_eq!(st.engaged_at_ms, Some(2_000));

    // Agent write rejected fail-closed with HumanTakeoverActive.
    let err = lock
        .check_write_allowed(&agent, 2_500)
        .expect_err("agent must be blocked");
    assert!(matches!(err, DaemonError::HumanTakeoverActive { .. }));
    assert_eq!(err.code(), "HUMAN_TAKEOVER_ACTIVE");

    // Agent cannot release or override active lock.
    assert!(matches!(
        lock.release(&agent, 2_600),
        Err(DaemonError::AgentLockReleaseDenied)
    ));
    assert!(lock.snapshot().active);

    // Human write succeeds and refreshes idle timer to 10_000 ms.
    assert!(lock.check_write_allowed(&ActorId::Human, 10_000).is_ok());
    assert_eq!(lock.snapshot().last_human_activity_ms, Some(10_000));

    // At 39_999 ms (29.999 s after last human activity), still locked.
    assert!(lock.check_write_allowed(&agent, 39_999).is_err());

    // At 40_000 ms (30.000 s after last human activity), auto-releases.
    assert!(lock.check_write_allowed(&agent, 40_000).is_ok());
    assert!(!lock.snapshot().active);

    // Manual-only mode (idle_release_secs = 0) never auto-releases.
    let mut manual = HumanTakeoverLock::new(0);
    manual
        .engage(&ActorId::Human, 1_000, "manual_toggle")
        .expect("engage");
    assert!(manual.check_write_allowed(&agent, 999_999_999).is_err());
    let released = manual
        .release(&ActorId::Human, 999_999_999)
        .expect("human release");
    assert!(!released.active);
    assert!(manual.check_write_allowed(&agent, 1_000_000_000).is_ok());
}

#[test]
fn config_fail_closed_invariants() {
    assert!(PixelConfig::default().validate().is_ok());

    let bad_cases = [
        "schema_version = 2\n",
        "schema_version = 1\nlocal_only = false\n",
        "schema_version = 1\nunknown_field = true\n",
        "schema_version = 1\n[takeover_lock]\nenabled = false\n",
        "schema_version = 1\n[takeover_lock]\nallow_agent_release = true\n",
        "schema_version = 1\n[takeover_lock]\nidle_release_secs = 3601\n",
        "schema_version = 1\n[export]\nallowed_roots = []\n",
        "schema_version = 1\n[export]\nreject_symlinks = false\n",
        "schema_version = 1\n[export]\natomic_writes = false\n",
        "schema_version = 1\n[canvas]\nmax_width = 4096\n",
        "schema_version = 1\n[history]\nmax_undo_steps = 0\n",
    ];
    for raw in bad_cases {
        assert!(
            PixelConfig::parse_toml(raw).is_err(),
            "expected config rejection for:\n{raw}"
        );
    }
}

#[test]
fn workspace_path_canonicalization_blocks_traversal_and_symlinks() {
    let dir = temp_dir("paths");
    let workspace = dir.join("workspace");
    let outside = dir.join("outside");
    fs::create_dir_all(workspace.join("sprites")).expect("mkdir workspace");
    fs::create_dir_all(&outside).expect("mkdir outside");
    fs::write(outside.join("secret.txt"), b"nope").expect("write outside");

    // Valid confined path succeeds.
    let (root, resolved) = resolve_workspace_path(
        std::slice::from_ref(&workspace),
        Path::new("sprites/hero.opix"),
    )
    .expect("confined path");
    assert!(resolved.starts_with(&root));
    assert!(resolved.ends_with("sprites/hero.opix"));

    // Parent traversal rejected.
    assert!(matches!(
        resolve_workspace_path(
            std::slice::from_ref(&workspace),
            Path::new("../outside/secret.txt")
        ),
        Err(DaemonError::PathRejected { .. })
    ));

    // Outside absolute path rejected.
    assert!(matches!(
        resolve_workspace_path(
            std::slice::from_ref(&workspace),
            &outside.join("secret.txt")
        ),
        Err(DaemonError::PathRejected { .. })
    ));

    // Safe path syntax rejects NUL/control/double-slash/trailing-slash.
    assert!(validate_safe_path_str("~/ok/path").is_ok());
    assert!(validate_safe_path_str("/ok/path").is_ok());
    assert!(validate_safe_path_str("relative/path").is_err());
    assert!(validate_safe_path_str("/bad//path").is_err());
    assert!(validate_safe_path_str("/bad/../path").is_err());
    assert!(validate_safe_path_str("/bad/path/").is_err());
    assert!(validate_safe_path_str("/bad\0path").is_err());

    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let link = workspace.join("escape_link");
        symlink(&outside, &link).expect("create symlink");
        assert!(matches!(
            resolve_workspace_path(
                std::slice::from_ref(&workspace),
                Path::new("escape_link/secret.txt")
            ),
            Err(DaemonError::PathRejected {
                reason: "symlink_not_allowed"
            })
        ));

        // ensure_state_dir tightens permissions to 0700 and rejects symlinks.
        let state_dir = dir.join("state");
        fs::create_dir_all(&state_dir).expect("mkdir state");
        fs::set_permissions(&state_dir, fs::Permissions::from_mode(0o755)).expect("chmod 755");
        ensure_state_dir(&state_dir).expect("tighten state dir");
        let mode = fs::symlink_metadata(&state_dir)
            .expect("stat state")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);

        let sym_state = dir.join("state_sym");
        symlink(&state_dir, &sym_state).expect("symlink state");
        assert!(matches!(
            ensure_state_dir(&sym_state),
            Err(DaemonError::PathRejected {
                reason: "state_dir_is_symlink"
            })
        ));
    }

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn peer_auth_tokens_and_framing_bounds_fail_closed() {
    use owo_pixeld::abilities::pixel_ability_manifest;
    use owo_pixeld::ctl::{
        MAX_FRAME_BYTES, MAX_JSON_DEPTH, check_json_depth, is_valid_topic_pattern, read_frame,
        validate_frame_len,
    };
    use owo_pixeld::engine::PixelEngine;
    use owo_pixeld::peer_auth::{AuditToken, INVALID_AUDIT_TOKEN, validate_audit_token_fields};
    use serde_json::{Map, Value, json};

    // Zero token and INVALID_AUDIT_TOKEN rejected.
    let zero_tok: AuditToken = [0; 8];
    assert!(validate_audit_token_fields(&zero_tok, 501, Some(20), Some(100)).is_err());
    assert!(validate_audit_token_fields(&INVALID_AUDIT_TOKEN, 501, Some(20), Some(100)).is_err());
    // Mismatched UID or PID rejected.
    let valid_tok: AuditToken = [1, 501, 20, 501, 20, 100, 0, 1];
    assert!(validate_audit_token_fields(&valid_tok, 502, Some(20), Some(100)).is_err());
    assert!(validate_audit_token_fields(&valid_tok, 501, Some(20), Some(101)).is_err());
    assert!(validate_audit_token_fields(&valid_tok, 501, Some(20), Some(100)).is_ok());

    // Framing bounds: 0 -> INVALID_FRAME, > 256 KiB -> FRAME_TOO_LARGE before allocation.
    assert_eq!(
        validate_frame_len(0, MAX_FRAME_BYTES)
            .expect_err("0-len")
            .code(),
        "INVALID_FRAME"
    );
    assert_eq!(
        validate_frame_len((MAX_FRAME_BYTES as u32) + 1, MAX_FRAME_BYTES)
            .expect_err("oversized")
            .code(),
        "FRAME_TOO_LARGE"
    );
    assert!(validate_frame_len(MAX_FRAME_BYTES as u32, MAX_FRAME_BYTES).is_ok());

    // Invalid UTF-8 -> INVALID_UTF8; JSON nesting depth > 64 -> JSON_DEPTH_EXCEEDED.
    let bad_utf8: [u8; 6] = [0, 0, 0, 2, 0xFF, 0xFE];
    assert_eq!(
        read_frame(&mut &bad_utf8[..], MAX_FRAME_BYTES)
            .expect_err("bad utf8")
            .code(),
        "INVALID_UTF8"
    );
    let deep = format!(
        "{}0{}",
        "[".repeat(MAX_JSON_DEPTH + 1),
        "]".repeat(MAX_JSON_DEPTH + 1)
    );
    assert_eq!(
        check_json_depth(deep.as_bytes(), MAX_JSON_DEPTH)
            .expect_err("deep json")
            .code(),
        "JSON_DEPTH_EXCEEDED"
    );

    // Topic pattern validation per event.schema.json.
    assert!(is_valid_topic_pattern("pixel.*"));
    assert!(is_valid_topic_pattern("pixel.dirty_rect"));
    assert!(!is_valid_topic_pattern("pixel"));
    assert!(!is_valid_topic_pattern("a.b.c.d.e"));

    // Fail-closed lock_release on omitted or non-string actor + oversized reason rejection.
    let mut eng = PixelEngine::new(PixelConfig::default(), Vec::new()).expect("engine");
    let mut human_args = Map::new();
    human_args.insert("actor".into(), Value::String("human".into()));
    eng.dispatch_command("pixel.lock_engage", &human_args, 1_000)
        .expect("human engage");
    assert_eq!(
        eng.dispatch_command("pixel.lock_release", &Map::new(), 1_100)
            .expect_err("empty args must fail closed")
            .code(),
        "AGENT_LOCK_RELEASE_DENIED"
    );
    for bad_actor in [Value::Null, json!(123), json!({})] {
        let mut m = Map::new();
        m.insert("actor".into(), bad_actor);
        assert_eq!(
            eng.dispatch_command("pixel.lock_release", &m, 1_200)
                .expect_err("non-string actor must fail")
                .code(),
            "INVALID_PARAMS"
        );
    }
    assert!(eng.takeover_snapshot().active);

    // Oversized reason rejected before mutation.
    let mut huge_reason = Map::new();
    huge_reason.insert("actor".into(), Value::String("human".into()));
    huge_reason.insert("reason".into(), Value::String("x".repeat(256)));
    assert_eq!(
        eng.dispatch_command("pixel.lock_engage", &huge_reason, 1_300)
            .expect_err("oversized reason")
            .code(),
        "INVALID_PARAMS"
    );

    // Ability manifest has non-empty commands, events, and pixel surface.
    let manifest = pixel_ability_manifest();
    assert!(!manifest.commands.is_empty());
    assert!(!manifest.events.is_empty());
    assert_eq!(manifest.surfaces.len(), 1);
    assert_eq!(manifest.surfaces[0].surface, "pixel");
    assert!(
        manifest.commands.iter().all(|c| !c.requires_approval),
        "default-open manifest must advertise requires_approval=false"
    );

    // Live ApprovalRequirements are reflected accurately in ability manifest.
    let opt_in = owo_pixeld::abilities::pixel_ability_manifest_with_approvals(
        owo_pixeld::policy::ApprovalRequirements {
            baseline_overwrite: true,
            export_outside_workspace: false,
            config_write: true,
        },
    );
    let find_req = |name: &str| {
        opt_in
            .commands
            .iter()
            .find(|c| c.name == name)
            .map(|c| c.requires_approval)
    };
    assert_eq!(find_req("pixel.baseline_overwrite"), Some(true));
    assert_eq!(find_req("pixel.export_outside_workspace"), Some(false));
    assert_eq!(find_req("pixel.config_write"), Some(true));
    assert_eq!(find_req("pixel.paint_batch"), Some(false));
}
