//! Tier 2 live event-stream & silent-drop regression tests for issue #64.
//! Verifies:
//! 1. Live `DaemonServer` `control.sock` normal `event.emit` fan-out delivery.
//! 2. Slow-subscriber lag/eviction telemetry (`dropped`, `lagged`, `event.lagged` notice).
//! 3. Disconnected-subscriber eviction telemetry (`disconnected`).
//! 4. `EventHub::publish` structured `PublishReport` counts.
//! 5. `McpServer` serialization error fallback returning JSON-RPC `-32603` `INTERNAL_ERROR`.

#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use owo_pixeld::config::PixelConfig;
use owo_pixeld::control::{
    DaemonOptions, DaemonServer, EventHub, PublishReport, SUBSCRIBER_QUEUE_CAP,
};
use owo_pixeld::ctl::{
    ClientIdentity, CtlClient, Envelope, EventLaggedParams, HelloParams, MAX_FRAME_BYTES,
    MIN_PROTOCOL_VERSION, PROTOCOL_NAME, PROTOCOL_VERSION, PeerRole,
};
use owo_pixeld::engine::PixelEventNotification;
use owo_pixeld::error::DaemonError;
use owo_pixeld::mcp::serialize_jsonrpc_value;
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

fn event_hub_detail(client: &mut CtlClient) -> String {
    let health = client.call("health.get", Map::new()).expect("health.get");
    health
        .get("services")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|svc| svc.get("subsystems"))
        .and_then(Value::as_array)
        .and_then(|subs| {
            subs.iter()
                .find(|s| s.get("name").and_then(Value::as_str) == Some("event_hub"))
        })
        .and_then(|s| s.get("detail"))
        .and_then(Value::as_str)
        .expect("event_hub subsystem detail")
        .to_owned()
}

#[test]
fn live_daemon_event_stream_delivery_lag_eviction_and_disconnect() {
    let base = short_tmp_dir("t2-evstream");
    let state_dir = base.join("st");
    let workspace = base.join("ws");
    fs::create_dir_all(&workspace).expect("mkdir ws");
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

    let state = server.state();
    let srv_handle = thread::spawn(move || server.serve().expect("serve"));

    // Connect writer and fast subscriber.
    let mut writer = connect_and_hello(&sock, "writer");
    let mut fast_sub = connect_and_hello(&sock, "fast-sub");
    let mut sub_params = Map::new();
    sub_params.insert("topics".into(), json!(["pixel.*"]));
    fast_sub
        .call("event.subscribe", sub_params.clone())
        .expect("fast subscribe");
    fast_sub
        .set_read_timeout(Some(Duration::from_millis(500)))
        .expect("fast timeout");

    // 1. Normal delivery: create a doc and verify fast subscriber receives it cleanly.
    let created = invoke(
        &mut writer,
        "pixel.doc_create",
        json!({ "width": 8, "height": 8, "actor": "agent:tester" }),
    )
    .expect("doc_create");
    let doc_id = created
        .get("output")
        .and_then(|o| o.get("doc_id"))
        .and_then(Value::as_str)
        .expect("doc_id")
        .to_owned();

    let first_env = fast_sub.recv_envelope().expect("receive doc_create event");
    match first_env {
        Envelope::Notify { method, params, .. } => {
            assert_eq!(method, "event.emit");
            assert_eq!(
                params.get("topic").and_then(Value::as_str),
                Some("pixel.doc.changed")
            );
        }
        other => panic!("expected event.emit notify, got {other:?}"),
    }
    let detail_clean = event_hub_detail(&mut writer);
    assert!(
        detail_clean.contains("dropped=0")
            && detail_clean.contains("lagged=0")
            && detail_clean.contains("disconnected=0"),
        "expected clean event_hub telemetry, got: {detail_clean}"
    );

    // 2. Slow-subscriber lag/eviction: connect slow_sub, do NOT read while flooding > SUBSCRIBER_QUEUE_CAP events.
    let mut slow_sub = connect_and_hello(&sock, "slow-sub");
    slow_sub
        .call("event.subscribe", sub_params.clone())
        .expect("slow subscribe");

    // Flood until slow_sub overflows SUBSCRIBER_QUEUE_CAP (64) + kernel buffer on any OS.
    let mut fast_received = 0usize;
    let mut last_seq = 0u64;
    let max_draws = 2048usize;
    for i in 0..max_draws {
        let x = (i % 8) as u32;
        let y = ((i / 8) % 8) as u32;
        invoke(
            &mut writer,
            "pixel.paint_batch",
            json!({
                "doc_id": doc_id,
                "actor": "agent:tester",
                "label": "flood",
                "layer_id": 1,
                "frame_id": 1,
                "edits": [{ "x": x, "y": y, "rgba": [255, 0, (i % 255) as u8, 255] }]
            }),
        )
        .expect("paint_batch");
        let env = fast_sub.recv_envelope().expect("fast_sub recv");
        match env {
            Envelope::Notify { method, seq, .. } => {
                assert_eq!(method, "event.emit");
                let s = seq.expect("seq");
                assert!(s > last_seq, "expected monotonic seq {s} > {last_seq}");
                last_seq = s;
                fast_received += 1;
            }
            other => panic!("unexpected envelope for fast_sub: {other:?}"),
        }
        if state.hub.lagged_evictions_total() >= 1 {
            break;
        }
    }
    assert!(fast_received >= SUBSCRIBER_QUEUE_CAP);

    // Verify slow subscriber was evicted with lag telemetry surfaced.
    assert!(
        state.hub.lagged_evictions_total() >= 1,
        "expected lagged_evictions_total >= 1"
    );
    assert!(
        state.hub.dropped_total() >= 1,
        "expected dropped_total >= 1"
    );
    let detail_lagged = event_hub_detail(&mut writer);
    assert!(
        !detail_lagged.contains("lagged=0"),
        "expected non-zero lagged count in health.get, got: {detail_lagged}"
    );

    // Drain slow_sub and verify it receives a canonical `owo-ctl/v1` `event.lagged` notification
    // with ZERO stale `event.emit` frames delivered after it.
    slow_sub
        .set_read_timeout(Some(Duration::from_millis(250)))
        .expect("slow timeout");
    let mut saw_lagged_notice = false;
    let mut emits_after_lagged = 0usize;
    for _ in 0..(fast_received + 16) {
        match slow_sub.recv_envelope() {
            Ok(Envelope::Notify { method, params, .. }) if method == "event.lagged" => {
                let parsed: EventLaggedParams = serde_json::from_value(Value::Object(params))
                    .expect(
                        "event.lagged params must match canonical owo-ctl/v1 EventLaggedParams",
                    );
                assert!(
                    parsed.dropped_count >= 1,
                    "expected dropped_count >= 1, got {}",
                    parsed.dropped_count
                );
                assert!(
                    parsed.next_seq >= 1,
                    "expected next_seq >= 1, got {}",
                    parsed.next_seq
                );
                saw_lagged_notice = true;
            }
            Ok(Envelope::Notify { method, .. }) if method == "event.emit" && saw_lagged_notice => {
                emits_after_lagged += 1;
            }
            Ok(_) => continue,
            Err(_) => break,
        }
    }
    assert!(
        saw_lagged_notice,
        "expected evicted slow subscriber to receive explicit event.lagged notification"
    );
    assert_eq!(
        emits_after_lagged, 0,
        "expected zero stale event.emit frames after event.lagged"
    );

    // 3. Disconnected subscriber eviction: verify unit-level disconnected path via EventHub::publish.
    let hub = EventHub::default();
    let (tx_ok, _rx_ok) = mpsc::sync_channel(4);
    let (tx_full, _rx_full) = mpsc::sync_channel(1);
    let (tx_disc, rx_disc) = mpsc::sync_channel(1);
    drop(rx_disc);
    hub.subscribe(1, &["pixel.*".into()], tx_ok).expect("sub 1");
    hub.subscribe(2, &["pixel.*".into()], tx_full)
        .expect("sub 2");
    hub.subscribe(3, &["pixel.*".into()], tx_disc)
        .expect("sub 3");

    let notif = PixelEventNotification {
        topic: "pixel.dirty_rect".into(),
        seq: 1,
        doc_id: Some("doc_1".into()),
        revision: 1,
        actor: "agent:test".into(),
        batch_id: None,
        dirty_rect: None,
        layer_id: None,
        frame_id: None,
        kind: "draw".into(),
        label: None,
        takeover_active: None,
    };
    let report1 = hub.publish(&notif).expect("publish 1");
    assert_eq!(
        report1,
        PublishReport {
            delivered: 2,
            dropped_lagged: 0,
            dropped_disconnected: 1,
        }
    );
    assert_eq!(hub.disconnected_evictions_total(), 1);
    assert_eq!(hub.lagged_evictions_total(), 0);

    // Second publish overflows sub 2 (cap 1, unread).
    let report2 = hub.publish(&notif).expect("publish 2");
    assert_eq!(
        report2,
        PublishReport {
            delivered: 1,
            dropped_lagged: 1,
            dropped_disconnected: 0,
        }
    );
    assert_eq!(hub.lagged_evictions_total(), 1);
    assert_eq!(hub.dropped_total(), 2);

    // Clean shutdown.
    state.shutdown.store(true, Ordering::SeqCst);
    drop(slow_sub);
    drop(fast_sub);
    drop(writer);
    srv_handle.join().expect("join server");
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn mcp_serialization_failure_returns_structured_internal_error() {
    struct AlwaysFailSerialize;
    impl serde::Serialize for AlwaysFailSerialize {
        fn serialize<S>(&self, _serializer: S) -> Result<S::Ok, S::Error>
        where
            S: serde::Serializer,
        {
            Err(serde::ser::Error::custom("simulated serializer failure"))
        }
    }

    let raw = serialize_jsonrpc_value(json!(42), &AlwaysFailSerialize);
    let parsed: Value = serde_json::from_str(&raw).expect("fallback must be valid JSON");
    assert_eq!(parsed.get("jsonrpc").and_then(Value::as_str), Some("2.0"));
    assert_eq!(parsed.get("id").and_then(Value::as_i64), Some(42));
    assert_eq!(
        parsed
            .get("error")
            .and_then(|e| e.get("code"))
            .and_then(Value::as_i64),
        Some(-32603)
    );
    assert_eq!(
        parsed
            .get("error")
            .and_then(|e| e.get("data"))
            .and_then(|d| d.get("error_code"))
            .and_then(Value::as_str),
        Some("INTERNAL_ERROR")
    );
    assert!(
        parsed
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .contains("simulated serializer failure")
    );
}
