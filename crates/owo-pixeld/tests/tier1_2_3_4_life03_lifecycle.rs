//! 4-tier verification suite for `#70` (`[LIFE-03]`):
//! - Tier 1 (Unit): Capability advertisement (`"lifecycle"`, `"update"`) and strict schema/model validation boundaries for `lifecycle.{close_windows,quit}` and `update.{prepare,drain}`.
//! - Tier 2 (Integration): Live `DaemonServer` over `control.sock` and mock `owod.sock` bridge verifying `hello`/`register`/`abilities.get` capabilities, `lifecycle.close_windows` liveness, `lifecycle.quit` ACK-before-exit, `update.prepare` ready/busy/force, `update.drain` deadline validation + ACK-before-exit, and schema conformance.
//! - Tier 3 (Sim): Deterministic multi-step lifecycle/drain state transition where an in-flight export/render job finishes mid-drain before clean shutdown.
//! - Tier 4 (Fuzz/Adversarial): Malformed, unknown-field, out-of-range, and conflicting payloads across all 4 RPCs verifying fail-closed `INVALID_PARAMS` without crashing or shutting down `owo-pixeld`.

#![cfg(unix)]

use std::fs;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use owo_pixeld::config::PixelConfig;
use owo_pixeld::control::{DaemonOptions, DaemonServer, DaemonState, pixel_server_config};
use owo_pixeld::ctl::{
    CAPABILITY_LIFECYCLE, ClientIdentity, CtlClient, Envelope, ErrorCode, HelloParams,
    HelloSnapshot, LifecycleCloseWindowsParams, LifecycleCloseWindowsResult, LifecycleQuitParams,
    LifecycleQuitResult, MAX_FRAME_BYTES, MIN_PROTOCOL_VERSION, PROTOCOL_NAME, PROTOCOL_VERSION,
    PeerRole, ThemePreset, UpdateDrainParams, UpdateDrainResult, UpdatePrepareParams,
    UpdatePrepareResult, negotiate_hello_params, read_frame, write_frame,
};
use owo_pixeld::error::DaemonError;
use owo_pixeld::policy::ApprovalRequirements;
use serde_json::{Map, Value, json};

fn unique_tmp_dir(tag: &str) -> PathBuf {
    let base = PathBuf::from("/Volumes/Tabletop/.tmp");
    let root = if base.is_dir() {
        base
    } else {
        std::env::temp_dir()
    };
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = root.join(format!("p70-{tag}-{:x}", nanos & 0xFFFF_FFFF));
    fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

fn spawn_daemon(
    dir: &Path,
    owod_socket_path: Option<PathBuf>,
) -> (PathBuf, Arc<DaemonState>, thread::JoinHandle<()>) {
    let sock = dir.join("c.sock");
    let state_dir = dir.join("state");
    let opts = DaemonOptions {
        config: PixelConfig::default(),
        config_path: None,
        state_dir,
        control_socket_path: sock.clone(),
        owod_socket_path,
        allowed_roots_override: Some(vec![dir.to_path_buf()]),
        approval_requirements: ApprovalRequirements::default(),
    };
    let server = DaemonServer::bind(opts).expect("bind DaemonServer");
    let state = server.state();
    let handle = thread::spawn(move || {
        server.serve().expect("DaemonServer::serve");
    });
    (sock, state, handle)
}

fn connect_client(sock: &Path) -> (CtlClient, owo_pixeld::ctl::HelloResult) {
    let mut client =
        CtlClient::connect(sock, Duration::from_secs(3)).expect("connect to control.sock");
    let hello = HelloParams {
        protocol: PROTOCOL_NAME.to_owned(),
        protocol_version: PROTOCOL_VERSION,
        min_protocol_version: MIN_PROTOCOL_VERSION,
        spec_version: None,
        role: PeerRole::Client,
        client: ClientIdentity {
            service_id: None,
            version: "0.1.0".into(),
            pid: std::process::id(),
            instance_id: format!("life03_test_{}", std::process::id()),
        },
        max_frame_bytes: MAX_FRAME_BYTES as u32,
        capabilities: vec!["events".into(), "commands".into(), "health".into()],
    };
    let hello_res = client.handshake(&hello).expect("hello handshake");
    (client, hello_res)
}

fn obj(val: Value) -> Map<String, Value> {
    match val {
        Value::Object(m) => m,
        other => panic!("expected JSON object, got {other:?}"),
    }
}

fn assert_invalid_params(res: Result<Map<String, Value>, DaemonError>, label: &str) {
    match res {
        Err(DaemonError::Remote(err)) => {
            assert_eq!(
                err.code,
                ErrorCode::InvalidParams,
                "{label}: expected InvalidParams, got {:?}",
                err.code
            );
        }
        other => panic!("{label}: expected Remote(InvalidParams), got {other:?}"),
    }
}

// ============================================================================
// Tier 1 (Unit): Capabilities & Schema Model Validation
// ============================================================================

#[test]
fn tier1_capabilities_advertise_lifecycle_and_update() {
    let cfg = pixel_server_config();
    assert!(
        cfg.capabilities.iter().any(|c| c == CAPABILITY_LIFECYCLE),
        "pixel_server_config must advertise '{CAPABILITY_LIFECYCLE}', got {:?}",
        cfg.capabilities
    );
    assert!(
        cfg.capabilities.iter().any(|c| c == "update"),
        "pixel_server_config must advertise 'update', got {:?}",
        cfg.capabilities
    );
}

#[test]
fn tier1_schema_model_validation_boundaries() {
    // lifecycle.close_windows
    let valid_all: LifecycleCloseWindowsParams =
        serde_json::from_value(json!({ "all": true })).expect("parse all=true");
    assert!(valid_all.validate().is_ok());

    let valid_surf: LifecycleCloseWindowsParams =
        serde_json::from_value(json!({ "surface": "pixel", "all": false }))
            .expect("parse surface+all=false");
    assert!(valid_surf.validate().is_ok());

    let empty_close: LifecycleCloseWindowsParams =
        serde_json::from_value(json!({})).expect("parse empty");
    assert!(empty_close.validate().is_err());

    let conflict_close: LifecycleCloseWindowsParams =
        serde_json::from_value(json!({ "surface": "pixel", "all": true })).expect("parse conflict");
    assert!(conflict_close.validate().is_err());

    // lifecycle.quit
    let valid_quit: LifecycleQuitParams =
        serde_json::from_value(json!({ "reason": "user_quit", "deadline_ms": 500 }))
            .expect("parse valid quit");
    assert!(valid_quit.validate().is_ok());
    let low_quit: LifecycleQuitParams =
        serde_json::from_value(json!({ "deadline_ms": 499 })).expect("parse low deadline");
    assert!(low_quit.validate().is_err());
    let high_quit: LifecycleQuitParams =
        serde_json::from_value(json!({ "deadline_ms": 60_001 })).expect("parse high deadline");
    assert!(high_quit.validate().is_err());

    // update.prepare
    let valid_prep: UpdatePrepareParams =
        serde_json::from_value(json!({ "target_version": "0.2.0" })).expect("parse valid prepare");
    assert!(valid_prep.validate().is_ok());
    let empty_ver: UpdatePrepareParams =
        serde_json::from_value(json!({ "target_version": "" })).expect("parse empty version");
    assert!(empty_ver.validate().is_err());

    // update.drain
    let valid_drain: UpdateDrainParams =
        serde_json::from_value(json!({ "target_version": "0.2.0", "deadline_ms": 500 }))
            .expect("parse valid drain");
    assert!(valid_drain.validate().is_ok());
    let valid_legacy: UpdateDrainParams =
        serde_json::from_value(json!({ "target_version": "0.2.0", "timeout_ms": 60_000 }))
            .expect("parse legacy timeout_ms");
    assert!(valid_legacy.validate().is_ok());
    let both_drain: UpdateDrainParams = serde_json::from_value(json!({
        "target_version": "0.2.0",
        "deadline_ms": 1000,
        "timeout_ms": 1000
    }))
    .expect("parse both deadline and timeout");
    assert!(both_drain.validate().is_err());
    let neither_drain: UpdateDrainParams =
        serde_json::from_value(json!({ "target_version": "0.2.0" })).expect("parse neither");
    assert!(neither_drain.validate().is_err());
}

// ============================================================================
// Tier 2 (Integration): Live control.sock & owod.sock RPCs
// ============================================================================

#[test]
fn tier2_hello_and_abilities_advertise_lifecycle_and_update() {
    let dir = unique_tmp_dir("caps");
    let (sock, state, handle) = spawn_daemon(&dir, None);

    let (mut client, hello_res) = connect_client(&sock);
    assert!(
        hello_res
            .capabilities
            .iter()
            .any(|c| c == CAPABILITY_LIFECYCLE),
        "helloResult must advertise 'lifecycle': {:?}",
        hello_res.capabilities
    );
    assert!(
        hello_res.capabilities.iter().any(|c| c == "update"),
        "helloResult must advertise 'update': {:?}",
        hello_res.capabilities
    );

    let abilities = client
        .call("abilities.get", Map::new())
        .expect("abilities.get");
    let caps = abilities
        .get("products")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|p| p.get("capabilities"))
        .and_then(Value::as_array)
        .expect("products[0].capabilities array");
    assert!(
        caps.iter()
            .any(|v| v.as_str() == Some(CAPABILITY_LIFECYCLE))
    );
    assert!(caps.iter().any(|v| v.as_str() == Some("update")));

    state.shutdown.store(true, Ordering::SeqCst);
    drop(client);
    handle.join().expect("join daemon");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tier2_lifecycle_close_windows_returns_zero_and_keeps_daemon_alive() {
    let dir = unique_tmp_dir("closewin");
    let (sock, state, handle) = spawn_daemon(&dir, None);
    let (mut client, _) = connect_client(&sock);

    for params in [
        json!({ "all": true }),
        json!({ "surface": "pixel" }),
        json!({ "surface": "pixel", "all": false }),
    ] {
        let res_map = client
            .call("lifecycle.close_windows", obj(params.clone()))
            .expect("lifecycle.close_windows must succeed");
        let parsed: LifecycleCloseWindowsResult =
            serde_json::from_value(Value::Object(res_map)).expect("decode close_windows result");
        parsed.validate().expect("valid close_windows result");
        assert_eq!(parsed.closed_count, 0);
    }

    assert!(
        !state.shutdown.load(Ordering::SeqCst),
        "lifecycle.close_windows must not set shutdown"
    );
    let health = client
        .call("health.get", Map::new())
        .expect("daemon stays alive");
    assert_eq!(
        health.get("daemon_status").and_then(Value::as_str),
        Some("healthy")
    );

    state.shutdown.store(true, Ordering::SeqCst);
    drop(client);
    handle.join().expect("join daemon");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tier2_lifecycle_quit_flushes_ack_before_shutdown_on_control_sock() {
    let dir = unique_tmp_dir("quit");
    let (sock, state, handle) = spawn_daemon(&dir, None);
    let (mut client, _) = connect_client(&sock);

    let res_map = client
        .call(
            "lifecycle.quit",
            obj(json!({ "reason": "integration_test", "deadline_ms": 2000 })),
        )
        .expect("lifecycle.quit must flush ACK before exit");
    let parsed: LifecycleQuitResult =
        serde_json::from_value(Value::Object(res_map)).expect("decode lifecycle.quit result");
    parsed.validate().expect("valid lifecycle.quit result");
    assert!(parsed.accepted);
    assert!(parsed.exiting);

    let deadline = Instant::now() + Duration::from_secs(2);
    while !state.shutdown.load(Ordering::SeqCst) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        state.shutdown.load(Ordering::SeqCst),
        "lifecycle.quit must set state.shutdown after flushing ACK"
    );

    drop(client);
    handle.join().expect("daemon serve() exits cleanly");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tier2_owod_bridge_registers_lifecycle_and_handles_quit_ack_before_exit() {
    let dir = unique_tmp_dir("owod");
    let owod_sock = dir.join("o.sock");
    let listener = UnixListener::bind(&owod_sock).expect("bind mock owod.sock");
    listener
        .set_nonblocking(false)
        .expect("blocking mock owod listener");

    let mock_owod = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept pixeld bridge");
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("set read timeout");
        stream
            .set_write_timeout(Some(Duration::from_secs(3)))
            .expect("set write timeout");

        // 1. Expect hello with "lifecycle" and "update" capabilities.
        let Envelope::Req { id, method, params } =
            read_frame(&mut stream, MAX_FRAME_BYTES).expect("read hello")
        else {
            panic!("expected Req hello");
        };
        assert_eq!(method, "hello");
        let hello_caps = params
            .get("capabilities")
            .and_then(Value::as_array)
            .expect("hello.capabilities");
        assert!(
            hello_caps
                .iter()
                .any(|v| v.as_str() == Some(CAPABILITY_LIFECYCLE))
        );
        assert!(hello_caps.iter().any(|v| v.as_str() == Some("update")));

        let cfg = pixel_server_config();
        let hello_res = negotiate_hello_params(
            params,
            &cfg,
            "ses_0000000100000001".into(),
            HelloSnapshot {
                theme_preset: ThemePreset::OwoBrass,
                config_rev: 1,
            },
        )
        .expect("negotiate hello");
        write_frame(
            &mut stream,
            &Envelope::ResOk {
                id,
                result: obj(serde_json::to_value(&hello_res).expect("encode hello_res")),
            },
            MAX_FRAME_BYTES,
        )
        .expect("write hello ResOk");

        // 2. Expect register with "lifecycle" and "update" capabilities.
        let Envelope::Req { id, method, params } =
            read_frame(&mut stream, MAX_FRAME_BYTES).expect("read register")
        else {
            panic!("expected Req register");
        };
        assert_eq!(method, "register");
        let reg_caps = params
            .get("capabilities")
            .and_then(Value::as_array)
            .expect("register.capabilities");
        assert!(
            reg_caps
                .iter()
                .any(|v| v.as_str() == Some(CAPABILITY_LIFECYCLE))
        );
        assert!(reg_caps.iter().any(|v| v.as_str() == Some("update")));
        write_frame(
            &mut stream,
            &Envelope::ResOk {
                id,
                result: obj(json!({ "registered": true })),
            },
            MAX_FRAME_BYTES,
        )
        .expect("write register ResOk");

        // Helper to read next ResOk while skipping health.report notifications.
        fn read_res_ok(stream: &mut UnixStream, expected_id: u64) -> Map<String, Value> {
            loop {
                match read_frame(stream, MAX_FRAME_BYTES).expect("read bridge response") {
                    Envelope::ResOk { id: rid, result } if rid == expected_id => return result,
                    Envelope::Notify { .. } => continue,
                    other => panic!("unexpected envelope waiting for {expected_id}: {other:?}"),
                }
            }
        }

        // 3. Send lifecycle.close_windows over owod.sock.
        write_frame(
            &mut stream,
            &Envelope::Req {
                id: 10,
                method: "lifecycle.close_windows".into(),
                params: obj(json!({ "all": true })),
            },
            MAX_FRAME_BYTES,
        )
        .expect("send lifecycle.close_windows");
        let close_res: LifecycleCloseWindowsResult =
            serde_json::from_value(Value::Object(read_res_ok(&mut stream, 10)))
                .expect("decode close_windows");
        assert_eq!(close_res.closed_count, 0);

        // 4. Send update.prepare over owod.sock.
        write_frame(
            &mut stream,
            &Envelope::Req {
                id: 12,
                method: "update.prepare".into(),
                params: obj(json!({ "target_version": "0.2.0" })),
            },
            MAX_FRAME_BYTES,
        )
        .expect("send update.prepare");
        let prep_res: UpdatePrepareResult =
            serde_json::from_value(Value::Object(read_res_ok(&mut stream, 12)))
                .expect("decode update.prepare");
        assert!(prep_res.ready);

        // 5. Send lifecycle.quit over owod.sock and verify ACK arrives BEFORE disconnect.
        write_frame(
            &mut stream,
            &Envelope::Req {
                id: 14,
                method: "lifecycle.quit".into(),
                params: obj(json!({ "reason": "owod_stop", "deadline_ms": 2000 })),
            },
            MAX_FRAME_BYTES,
        )
        .expect("send lifecycle.quit");
        let quit_res: LifecycleQuitResult =
            serde_json::from_value(Value::Object(read_res_ok(&mut stream, 14)))
                .expect("decode lifecycle.quit");
        quit_res.validate().expect("valid quit ACK");
        assert!(quit_res.accepted && quit_res.exiting);
    });

    let (_sock, state, handle) = spawn_daemon(&dir, Some(owod_sock));
    mock_owod.join().expect("mock owod completed cleanly");
    handle
        .join()
        .expect("daemon exited cleanly after owod quit");
    assert!(state.shutdown.load(Ordering::SeqCst));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tier2_update_prepare_reports_ready_busy_and_force() {
    let dir = unique_tmp_dir("prep");
    let (sock, state, handle) = spawn_daemon(&dir, None);
    let (mut client, _) = connect_client(&sock);

    // Idle -> ready: true
    let idle_res: UpdatePrepareResult = serde_json::from_value(Value::Object(
        client
            .call("update.prepare", obj(json!({ "target_version": "0.2.0" })))
            .expect("idle update.prepare"),
    ))
    .expect("decode idle UpdatePrepareResult");
    idle_res.validate().expect("valid idle UpdatePrepareResult");
    assert!(idle_res.ready);
    assert!(idle_res.busy_reason.is_none());
    assert!(idle_res.retry_after_ms.is_none());

    // Busy -> ready: false with busy_reason + retry_after_ms
    let job_guard = state.begin_active_job();
    let busy_res: UpdatePrepareResult = serde_json::from_value(Value::Object(
        client
            .call("update.prepare", obj(json!({ "target_version": "0.2.0" })))
            .expect("busy update.prepare"),
    ))
    .expect("decode busy UpdatePrepareResult");
    busy_res.validate().expect("valid busy UpdatePrepareResult");
    assert!(!busy_res.ready);
    assert!(busy_res.busy_reason.is_some());
    assert!(
        busy_res
            .retry_after_ms
            .is_some_and(|ms| (100..=300_000).contains(&ms))
    );

    // Busy with force: true -> ready: true
    let forced_res: UpdatePrepareResult = serde_json::from_value(Value::Object(
        client
            .call(
                "update.prepare",
                obj(json!({ "target_version": "0.2.0", "force": true })),
            )
            .expect("forced update.prepare"),
    ))
    .expect("decode forced UpdatePrepareResult");
    forced_res
        .validate()
        .expect("valid forced UpdatePrepareResult");
    assert!(forced_res.ready);

    // Drop job -> ready: true again
    drop(job_guard);
    let recovered_res: UpdatePrepareResult = serde_json::from_value(Value::Object(
        client
            .call("update.prepare", obj(json!({ "target_version": "0.2.0" })))
            .expect("recovered update.prepare"),
    ))
    .expect("decode recovered UpdatePrepareResult");
    assert!(recovered_res.ready);

    state.shutdown.store(true, Ordering::SeqCst);
    drop(client);
    handle.join().expect("join daemon");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tier2_update_drain_validates_deadline_handles_busy_and_flushes_before_exit() {
    let dir = unique_tmp_dir("drain");
    let (sock, state, handle) = spawn_daemon(&dir, None);
    let (mut client, _) = connect_client(&sock);

    // Invalid deadline bounds / missing / conflicting fail closed.
    assert_invalid_params(
        client.call(
            "update.drain",
            obj(json!({ "target_version": "0.2.0", "deadline_ms": 499 })),
        ),
        "deadline_ms=499",
    );
    assert_invalid_params(
        client.call(
            "update.drain",
            obj(json!({ "target_version": "0.2.0", "deadline_ms": 60_001 })),
        ),
        "deadline_ms=60001",
    );
    assert_invalid_params(
        client.call("update.drain", obj(json!({ "target_version": "0.2.0" }))),
        "missing deadline_ms",
    );
    assert_invalid_params(
        client.call(
            "update.drain",
            obj(json!({ "target_version": "0.2.0", "deadline_ms": 1000, "timeout_ms": 1000 })),
        ),
        "both deadline_ms and timeout_ms",
    );
    assert!(!state.shutdown.load(Ordering::SeqCst));

    // Busy without force refuses drain after bounded wait and keeps daemon alive.
    let job_guard = state.begin_active_job();
    let busy_drain: UpdateDrainResult = serde_json::from_value(Value::Object(
        client
            .call(
                "update.drain",
                obj(json!({ "target_version": "0.2.0", "deadline_ms": 500 })),
            )
            .expect("busy update.drain returns result"),
    ))
    .expect("decode busy UpdateDrainResult");
    busy_drain.validate().expect("valid busy UpdateDrainResult");
    assert!(!busy_drain.ready);
    assert_eq!(busy_drain.exiting, Some(false));
    assert!(busy_drain.busy_reason.is_some());
    assert!(!state.shutdown.load(Ordering::SeqCst));
    drop(job_guard);

    // Idle drain with valid deadline_ms flushes ACK before exiting within deadline.
    let started = Instant::now();
    let ok_drain: UpdateDrainResult = serde_json::from_value(Value::Object(
        client
            .call(
                "update.drain",
                obj(json!({ "target_version": "0.2.0", "deadline_ms": 2000 })),
            )
            .expect("idle update.drain flushes ACK"),
    ))
    .expect("decode ok UpdateDrainResult");
    ok_drain.validate().expect("valid ok UpdateDrainResult");
    assert!(ok_drain.ready);
    assert_eq!(ok_drain.flushed, Some(true));
    assert_eq!(ok_drain.exiting, Some(true));

    drop(client);
    handle
        .join()
        .expect("daemon exits cleanly after update.drain");
    assert!(state.shutdown.load(Ordering::SeqCst));
    assert!(
        started.elapsed() < Duration::from_millis(2000),
        "daemon must exit within deadline_ms"
    );
    let _ = fs::remove_dir_all(&dir);
}

// ============================================================================
// Tier 3 (Sim): Deterministic Mid-Drain Active Job Completion
// ============================================================================

#[test]
fn tier3_sim_drain_waits_for_inflight_job_then_flushes_and_exits() {
    let dir = unique_tmp_dir("sim");
    let (sock, state, handle) = spawn_daemon(&dir, None);
    let (mut client, _) = connect_client(&sock);

    // Hold an active job and release it mid-drain.
    let job_guard = state.begin_active_job();
    let releaser = thread::spawn(move || {
        thread::sleep(Duration::from_millis(80));
        drop(job_guard);
    });

    let drain_res: UpdateDrainResult = serde_json::from_value(Value::Object(
        client
            .call(
                "update.drain",
                obj(json!({ "target_version": "0.2.0", "timeout_ms": 1500 })),
            )
            .expect("drain succeeds once in-flight job completes"),
    ))
    .expect("decode UpdateDrainResult");
    drain_res.validate().expect("valid UpdateDrainResult");
    assert!(drain_res.ready);
    assert_eq!(drain_res.flushed, Some(true));
    assert_eq!(drain_res.exiting, Some(true));

    releaser.join().expect("join releaser");
    drop(client);
    handle.join().expect("daemon exits cleanly");
    assert!(state.shutdown.load(Ordering::SeqCst));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tier3_sim_drain_wait_exits_promptly_on_concurrent_shutdown() {
    let dir = unique_tmp_dir("sim-quit");
    let (sock, state, handle) = spawn_daemon(&dir, None);
    let (mut drain_client, _) = connect_client(&sock);
    let (mut quit_client, _) = connect_client(&sock);

    let _job_guard = state.begin_active_job();
    let started = Instant::now();
    let drain_thread = thread::spawn(move || {
        drain_client.call(
            "update.drain",
            obj(json!({ "target_version": "0.2.0", "deadline_ms": 60_000 })),
        )
    });

    thread::sleep(Duration::from_millis(40));
    let quit_res: LifecycleQuitResult = serde_json::from_value(Value::Object(
        quit_client
            .call(
                "lifecycle.quit",
                obj(json!({ "reason": "concurrent_quit" })),
            )
            .expect("lifecycle.quit flushes ACK"),
    ))
    .expect("decode quit ACK");
    assert!(quit_res.accepted && quit_res.exiting);

    let drain_reply = drain_thread
        .join()
        .expect("drain thread joins promptly")
        .expect("drain returns busy result on concurrent shutdown");
    let parsed: UpdateDrainResult =
        serde_json::from_value(Value::Object(drain_reply)).expect("decode drain reply");
    assert!(!parsed.ready);
    assert!(
        started.elapsed() < Duration::from_millis(1000),
        "drain wait must abort promptly on shutdown, took {:?}",
        started.elapsed()
    );

    drop(quit_client);
    handle.join().expect("daemon exits cleanly");
    let _ = fs::remove_dir_all(&dir);
}

// ============================================================================
// Tier 4 (Fuzz / Adversarial): Fail-Closed Validation Across All 4 RPCs
// ============================================================================

#[test]
fn tier4_fuzz_malformed_lifecycle_and_update_payloads_fail_closed() {
    let dir = unique_tmp_dir("fuzz");
    let (sock, state, handle) = spawn_daemon(&dir, None);
    let (mut client, _) = connect_client(&sock);

    let long_129 = "a".repeat(129);
    let long_65 = "v".repeat(65);

    let cases: Vec<(&str, Value, &str)> = vec![
        ("lifecycle.close_windows", json!({}), "close_windows empty"),
        (
            "lifecycle.close_windows",
            json!({ "all": false }),
            "close_windows all=false without surface",
        ),
        (
            "lifecycle.close_windows",
            json!({ "surface": "pixel", "all": true }),
            "close_windows conflicting surface+all=true",
        ),
        (
            "lifecycle.close_windows",
            json!({ "surface": "../escape" }),
            "close_windows traversal surface",
        ),
        (
            "lifecycle.close_windows",
            json!({ "all": true, "extra": 1 }),
            "close_windows unknown field",
        ),
        (
            "lifecycle.quit",
            json!({ "deadline_ms": 0 }),
            "quit deadline_ms=0",
        ),
        (
            "lifecycle.quit",
            json!({ "deadline_ms": 60_001 }),
            "quit deadline_ms>60000",
        ),
        (
            "lifecycle.quit",
            json!({ "reason": "" }),
            "quit empty reason",
        ),
        (
            "lifecycle.quit",
            json!({ "reason": long_129 }),
            "quit oversized reason",
        ),
        (
            "lifecycle.quit",
            json!({ "force": true }),
            "quit unknown field",
        ),
        (
            "update.prepare",
            json!({}),
            "prepare missing target_version",
        ),
        (
            "update.prepare",
            json!({ "target_version": "" }),
            "prepare empty target_version",
        ),
        (
            "update.prepare",
            json!({ "target_version": long_65 }),
            "prepare oversized target_version",
        ),
        (
            "update.prepare",
            json!({ "target_version": "0.2.0", "bogus": true }),
            "prepare unknown field",
        ),
        (
            "update.drain",
            json!({ "target_version": "", "deadline_ms": 1000 }),
            "drain empty target_version",
        ),
        (
            "update.drain",
            json!({ "target_version": "0.2.0", "deadline_ms": "1000" }),
            "drain string deadline_ms",
        ),
        (
            "update.drain",
            json!({ "target_version": "0.2.0", "timeout_ms": 499 }),
            "drain low timeout_ms",
        ),
        (
            "update.drain",
            json!({ "target_version": "0.2.0", "deadline_ms": 1000, "extra": "x" }),
            "drain unknown field",
        ),
    ];

    for (method, payload, label) in cases {
        assert_invalid_params(client.call(method, obj(payload)), label);
        assert!(
            !state.shutdown.load(Ordering::SeqCst),
            "{label}: invalid payload must never trigger shutdown"
        );
    }

    // Daemon remains healthy after adversarial inputs.
    let health = client
        .call("health.get", Map::new())
        .expect("health after fuzz");
    assert_eq!(
        health.get("daemon_status").and_then(Value::as_str),
        Some("healthy")
    );

    state.shutdown.store(true, Ordering::SeqCst);
    drop(client);
    handle.join().expect("join daemon");
    let _ = fs::remove_dir_all(&dir);
}
