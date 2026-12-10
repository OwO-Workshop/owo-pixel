//! Tier 2 (Integration, 1-5 s) verification for PIX-10 (`owo-pixeld`).
//! End-to-end `0600` `AF_UNIX` `control.sock` + `owod.sock` IPC tests:
//! peer auth, `owo-ctl/v1` health/abilities, concurrent readers, live `PixelEvent` /
//! `DirtyRect` fan-out, `HumanTakeoverActive` rejection, confined export, and oversized frame rejection.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use owo_pixeld::config::PixelConfig;
use owo_pixeld::control::{DaemonOptions, DaemonServer, write_raw_frame};
use owo_pixeld::ctl::{
    ClientIdentity, CtlClient, Envelope, ErrorCode, HelloParams, HelloResult, HelloSnapshot,
    LIVENESS_TIMEOUT_MS, MAX_FRAME_BYTES, MIN_PROTOCOL_VERSION, PING_INTERVAL_MS, PROTOCOL_NAME,
    PROTOCOL_VERSION, PROTOCOL_VERSION_STR, PeerRole, ProtocolCompat, ThemePreset, read_frame,
    write_frame,
};
use owo_pixeld::error::DaemonError;
use owo_pixeld::peer_auth::{bind_secure_unix_listener, verify_peer};
use serde_json::{Map, Value, json};

fn short_tmp_dir(tag: &str) -> PathBuf {
    let dir = PathBuf::from(format!(
        "/Volumes/Tabletop/.tmp/pxd-{tag}-{}",
        std::process::id()
    ));
    let dir = if Path::new("/Volumes/Tabletop/.tmp").is_dir() && dir.to_string_lossy().len() < 75 {
        dir
    } else {
        std::env::temp_dir().join(format!("pxd-{tag}-{}", std::process::id()))
    };
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create test dir");
    dir
}

fn connect_and_hello(sock: &Path, instance: &str) -> CtlClient {
    let mut client =
        CtlClient::connect(sock, Duration::from_secs(2)).expect("connect control.sock");
    let hello = HelloParams {
        protocol: PROTOCOL_NAME.to_owned(),
        protocol_version: PROTOCOL_VERSION,
        min_protocol_version: MIN_PROTOCOL_VERSION,
        spec_version: None,
        role: PeerRole::Client,
        client: ClientIdentity {
            service_id: None,
            version: "0.1.0".to_owned(),
            pid: std::process::id(),
            instance_id: instance.to_owned(),
        },
        max_frame_bytes: MAX_FRAME_BYTES as u32,
        capabilities: vec!["events".into(), "commands".into()],
    };
    client.handshake(&hello).expect("hello handshake");
    client
}

fn invoke(
    client: &mut CtlClient,
    command: &str,
    arguments: Value,
) -> Result<Map<String, Value>, DaemonError> {
    let mut params = Map::new();
    params.insert("command".into(), Value::String(command.to_owned()));
    params.insert("arguments".into(), arguments);
    client.call("command.invoke", params)
}

#[test]
fn end_to_end_control_sock_fanout_takeover_and_confinement() {
    let base = short_tmp_dir("t2-e2e");
    let state_dir = base.join("st");
    let workspace = base.join("ws");
    let outside = base.join("out");
    fs::create_dir_all(&workspace).expect("mkdir ws");
    fs::create_dir_all(&outside).expect("mkdir out");
    let sock = state_dir.join("control.sock");

    let server = DaemonServer::bind(DaemonOptions {
        config: PixelConfig::default(),
        config_path: None,
        state_dir: state_dir.clone(),
        control_socket_path: sock.clone(),
        owod_socket_path: None,
        allowed_roots_override: Some(vec![workspace.clone()]),
        approval_requirements: owo_pixeld::policy::ApprovalRequirements::default(),
    })
    .expect("bind daemon");

    // Verify 0700 state dir and 0600 control.sock permissions.
    let dir_mode = fs::symlink_metadata(&state_dir)
        .expect("stat state dir")
        .permissions()
        .mode()
        & 0o777;
    let sock_mode = fs::symlink_metadata(&sock)
        .expect("stat sock")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(dir_mode, 0o700);
    assert_eq!(sock_mode, 0o600);

    let state = server.state();
    let srv_handle = thread::spawn(move || server.serve().expect("serve"));

    // 1. Health + Abilities.
    let mut writer = connect_and_hello(&sock, "writer-1");
    let health = writer.call("health.get", Map::new()).expect("health.get");
    assert_eq!(
        health.get("daemon_status").and_then(Value::as_str),
        Some("healthy")
    );
    assert_eq!(
        health
            .get("daemon_protocol_version")
            .and_then(Value::as_str),
        Some(PROTOCOL_VERSION_STR)
    );
    assert_eq!(
        health
            .get("services")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|s| s.get("protocol_version"))
            .and_then(Value::as_str),
        Some(PROTOCOL_VERSION_STR)
    );

    let abilities = writer
        .call("abilities.get", Map::new())
        .expect("abilities.get");
    assert_eq!(
        abilities
            .get("products")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|p| p.get("protocol_version"))
            .and_then(Value::as_str),
        Some(PROTOCOL_VERSION_STR)
    );
    assert!(
        abilities
            .get("products")
            .and_then(Value::as_array)
            .is_some_and(|p| !p.is_empty())
    );

    // 2. Attach two live UI subscribers to `pixel.*`.
    let mut sub1 = connect_and_hello(&sock, "ui-sub-1");
    let mut sub2 = connect_and_hello(&sock, "ui-sub-2");
    let mut sub_params = Map::new();
    sub_params.insert("topics".into(), json!(["pixel.*"]));
    sub1.call("event.subscribe", sub_params.clone())
        .expect("sub1 subscribe");
    sub2.call("event.subscribe", sub_params)
        .expect("sub2 subscribe");

    // 3. Create doc + agent paint batch -> both subscribers receive live DirtyRect events!
    invoke(
        &mut writer,
        "pixel.doc_create",
        json!({ "doc_id": "sprite1", "width": 32, "height": 32, "color_mode": "rgba32", "actor": "agent:bot1" }),
    )
    .expect("doc_create");

    let paint_res = invoke(
        &mut writer,
        "pixel.paint_batch",
        json!({
            "doc_id": "sprite1",
            "actor": "agent:bot1",
            "label": "outline",
            "layer_id": 1,
            "frame_id": 1,
            "edits": [
                { "x": 4, "y": 5, "rgba": [255, 0, 0, 255] },
                { "x": 8, "y": 9, "rgba": [0, 255, 0, 255] }
            ]
        }),
    )
    .expect("paint_batch");
    let output = paint_res
        .get("output")
        .and_then(Value::as_object)
        .expect("paint output");
    assert_eq!(
        output["dirty_rect"],
        json!({ "x": 4, "y": 5, "w": 5, "h": 5 })
    );

    for sub in [&mut sub1, &mut sub2] {
        let ev1 = sub.recv_envelope().expect("recv doc_created");
        let ev2 = sub.recv_envelope().expect("recv dirty_rect");
        match ev1 {
            Envelope::Notify { method, params, .. } => {
                assert_eq!(method, "event.emit");
                assert_eq!(params["topic"], "pixel.doc.changed");
            }
            other => panic!("expected Notify, got {other:?}"),
        }
        match ev2 {
            Envelope::Notify { method, params, .. } => {
                assert_eq!(method, "event.emit");
                assert_eq!(params["topic"], "pixel.dirty_rect");
                assert_eq!(params["payload"]["actor"], "agent:bot1");
                assert_eq!(
                    params["payload"]["dirty_rect"],
                    json!({ "x": 4, "y": 5, "w": 5, "h": 5 })
                );
                assert_eq!(params["payload"]["layer_id"], 1);
                assert_eq!(params["payload"]["frame_id"], 1);
                assert!(params["payload"]["batch_id"].as_u64().is_some());
            }
            other => panic!("expected Notify, got {other:?}"),
        }
    }

    // 4. Instant Human Takeover Lock enforcement over AF_UNIX.
    invoke(
        &mut writer,
        "pixel.lock_engage",
        json!({ "actor": "human", "reason": "pointer_down" }),
    )
    .expect("human lock engage");

    let agent_err = invoke(
        &mut writer,
        "pixel.paint_batch",
        json!({
            "doc_id": "sprite1",
            "actor": "agent:bot1",
            "edits": [{ "x": 1, "y": 1, "rgba": [255, 255, 255, 255] }]
        }),
    )
    .expect_err("agent write must be rejected");
    match agent_err {
        DaemonError::Remote(obj) => {
            assert_eq!(obj.code, ErrorCode::Conflict);
            assert!(obj.message.contains("HumanTakeoverActive"));
        }
        other => panic!("expected Remote Conflict, got {other:?}"),
    }

    let release_err = invoke(
        &mut writer,
        "pixel.lock_release",
        json!({ "actor": "agent:bot1" }),
    )
    .expect_err("agent lock release must be denied");
    match release_err {
        DaemonError::Remote(obj) => assert_eq!(obj.code, ErrorCode::PolicyDenied),
        other => panic!("expected Remote PolicyDenied, got {other:?}"),
    }

    invoke(
        &mut writer,
        "pixel.paint_batch",
        json!({
            "doc_id": "sprite1",
            "actor": "human",
            "edits": [{ "x": 2, "y": 2, "rgba": [10, 20, 30, 255] }]
        }),
    )
    .expect("human write succeeds");
    invoke(
        &mut writer,
        "pixel.lock_release",
        json!({ "actor": "human" }),
    )
    .expect("human release");

    // 5. Confined workspace export succeeds; traversal rejected.
    invoke(
        &mut writer,
        "pixel.export_workspace",
        json!({ "doc_id": "sprite1", "actor": "agent:bot1", "path": "out.opix", "format": "opix" }),
    )
    .expect("confined export");
    assert!(workspace.join("out.opix").is_file());

    let trav_err = invoke(
        &mut writer,
        "pixel.export_workspace",
        json!({ "doc_id": "sprite1", "actor": "agent:bot1", "path": "../out/evil.opix", "format": "opix" }),
    )
    .expect_err("traversal must fail");
    assert!(matches!(trav_err, DaemonError::Remote(_)));
    assert!(!outside.join("evil.opix").exists());

    // 6. Concurrent readers run cleanly in parallel.
    let reader_handles: Vec<_> = (0..4)
        .map(|idx| {
            let s = sock.clone();
            thread::spawn(move || {
                let mut c = connect_and_hello(&s, &format!("reader-{idx}"));
                for _ in 0..5 {
                    let res = invoke(&mut c, "pixel.doc_inspect", json!({ "doc_id": "sprite1" }))
                        .expect("concurrent inspect");
                    assert_eq!(res["output"]["width"], 32);
                }
            })
        })
        .collect();
    for h in reader_handles {
        h.join().expect("reader thread");
    }

    // 7. Oversized frame (> 256 KiB) rejected before allocation; daemon stays healthy.
    {
        let mut raw = UnixStream::connect(&sock).expect("raw connect");
        let _ = write_raw_frame(&mut raw, (MAX_FRAME_BYTES as u32) + 1024, b"{}");
        drop(raw);
    }
    let health_after = writer
        .call("health.get", Map::new())
        .expect("daemon still healthy");
    assert_eq!(
        health_after.get("daemon_status").and_then(Value::as_str),
        Some("healthy")
    );

    drop(sub1);
    drop(sub2);
    drop(writer);
    state.shutdown.store(true, Ordering::SeqCst);
    srv_handle.join().expect("join server");
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn owod_bridge_registers_and_survives_hub_disconnect() {
    let base = short_tmp_dir("t2-owod");
    let state_dir = base.join("st");
    let control_sock = state_dir.join("control.sock");
    let owod_sock = base.join("owod.sock");

    let hub_listener = bind_secure_unix_listener(&owod_sock).expect("bind mock owod");
    let saw_register = Arc::new(AtomicBool::new(false));
    let saw_reg_clone = Arc::clone(&saw_register);

    let hub_thread = thread::spawn(move || {
        let (mut stream, _addr) = hub_listener.accept().expect("accept pixeld");
        let _peer = verify_peer(&stream).expect("verify pixeld peer");

        // Frame #1: hello from pixeld as product.
        match read_frame(&mut stream, MAX_FRAME_BYTES).expect("read hello") {
            Envelope::Req { id, method, params } => {
                assert_eq!(method, "hello");
                assert_eq!(params["role"], "product");
                assert_eq!(params["client"]["service_id"], "pixel");
                assert_eq!(params["protocol_version"], PROTOCOL_VERSION_STR);
                assert_eq!(params["min_protocol_version"], PROTOCOL_VERSION_STR);
                let res = HelloResult {
                    protocol: PROTOCOL_NAME.to_owned(),
                    negotiated_protocol_version: PROTOCOL_VERSION,
                    server_protocol_version: PROTOCOL_VERSION,
                    server_min_protocol_version: MIN_PROTOCOL_VERSION,
                    protocol_compat: Some(ProtocolCompat::Current),
                    daemon_version: "0.1.0".to_owned(),
                    session_id: "ses_0000000100000001".to_owned(),
                    max_frame_bytes: MAX_FRAME_BYTES as u32,
                    ping_interval_ms: PING_INTERVAL_MS,
                    idle_timeout_ms: LIVENESS_TIMEOUT_MS,
                    capabilities: vec!["registry".into()],
                    snapshot: HelloSnapshot {
                        theme_preset: ThemePreset::OwoBrass,
                        config_rev: 1,
                    },
                };
                let Value::Object(res_map) = serde_json::to_value(res).expect("encode hello")
                else {
                    unreachable!()
                };
                write_frame(
                    &mut stream,
                    &Envelope::ResOk {
                        id,
                        result: res_map,
                    },
                    MAX_FRAME_BYTES,
                )
                .expect("write hello ok");
            }
            other => panic!("expected hello Req, got {other:?}"),
        }

        // Frame #2: register from pixeld.
        match read_frame(&mut stream, MAX_FRAME_BYTES).expect("read register") {
            Envelope::Req { id, method, params } => {
                assert_eq!(method, "register");
                assert_eq!(params["service_id"], "pixel");
                assert_eq!(params["protocol_version"], PROTOCOL_VERSION_STR);
                assert_eq!(params["negotiated_protocol_version"], PROTOCOL_VERSION_STR);
                saw_reg_clone.store(true, Ordering::SeqCst);
                let mut res = Map::new();
                res.insert("registered".into(), Value::Bool(true));
                res.insert("service_id".into(), Value::String("pixel".into()));
                write_frame(
                    &mut stream,
                    &Envelope::ResOk { id, result: res },
                    MAX_FRAME_BYTES,
                )
                .expect("write register ok");
            }
            other => panic!("expected register Req, got {other:?}"),
        }

        // Send a Ping from mock owod and assert pixeld replies Pong (skipping any initial health.report Notify).
        write_frame(
            &mut stream,
            &Envelope::Ping { ts_ms: 4242 },
            MAX_FRAME_BYTES,
        )
        .expect("write ping");
        loop {
            match read_frame(&mut stream, MAX_FRAME_BYTES).expect("read pong") {
                Envelope::Notify { .. } => continue,
                Envelope::Pong { ts_ms } => {
                    assert_eq!(ts_ms, 4242);
                    break;
                }
                other => panic!("expected Pong, got {other:?}"),
            }
        }
    });

    let server = DaemonServer::bind(DaemonOptions {
        config: PixelConfig::default(),
        config_path: None,
        state_dir: state_dir.clone(),
        control_socket_path: control_sock.clone(),
        owod_socket_path: Some(owod_sock),
        allowed_roots_override: None,
        approval_requirements: owo_pixeld::policy::ApprovalRequirements::default(),
    })
    .expect("bind pixeld");
    let state = server.state();
    let srv_handle = thread::spawn(move || server.serve().expect("serve"));

    hub_thread.join().expect("hub thread");
    assert!(saw_register.load(Ordering::SeqCst));

    // Pillar 1: control.sock continues serving standalone after mock owod disconnects.
    let mut client = connect_and_hello(&control_sock, "standalone-check");
    let health = client
        .call("health.get", Map::new())
        .expect("standalone health.get");
    assert_eq!(
        health.get("daemon_status").and_then(Value::as_str),
        Some("healthy")
    );

    drop(client);
    state.shutdown.store(true, Ordering::SeqCst);
    srv_handle.join().expect("join server");
    let _ = fs::remove_dir_all(&base);
}
