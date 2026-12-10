//! 4-Tier verification suite (RULE-030) for #43:
//! Canonical `owo-ctl` SemVer 2.0.0 migration, negotiation, and discovery surfaces.

#![cfg(unix)]

use std::fs;
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use owo_pixeld::abilities::pixel_ability_manifest;
use owo_pixeld::cli::invoke_daemon_command;
use owo_pixeld::config::PixelConfig;
use owo_pixeld::control::{DaemonOptions, DaemonServer, pixel_server_config};
use owo_pixeld::ctl::{
    ClientIdentity, CtlClient, CtlError, Envelope, ErrorCode, ErrorObject, HelloParams,
    HelloResult, HelloSnapshot, LEGACY_V1_VERSION_STR, LIVENESS_TIMEOUT_MS, MAX_FRAME_BYTES,
    MIN_PROTOCOL_VERSION, MIN_PROTOCOL_VERSION_STR, PING_INTERVAL_MS, PROTOCOL_NAME,
    PROTOCOL_VERSION, PROTOCOL_VERSION_STR, PeerRole, ProtocolCompat, ProtocolVersion, ThemePreset,
    UnsupportedVersionData, negotiate, negotiate_hello_params, read_frame, write_frame,
};
use owo_pixeld::error::DaemonError;
use owo_pixeld::peer_auth::{bind_secure_unix_listener, verify_peer};
use serde_json::{Map, Value, json};

fn short_tmp_dir(tag: &str) -> PathBuf {
    let dir = PathBuf::from(format!(
        "/Volumes/Tabletop/.tmp/px43-{tag}-{}",
        std::process::id()
    ));
    let dir = if Path::new("/Volumes/Tabletop/.tmp").is_dir() && dir.to_string_lossy().len() < 75 {
        dir
    } else {
        std::env::temp_dir().join(format!("px43-{tag}-{}", std::process::id()))
    };
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create test dir");
    dir
}

fn hello_json(pv: Value, min_pv: Value) -> Map<String, Value> {
    let Value::Object(map) = json!({
        "protocol": PROTOCOL_NAME,
        "protocol_version": pv,
        "min_protocol_version": min_pv,
        "role": "client",
        "client": {
            "service_id": "pixel",
            "version": "0.1.0",
            "pid": std::process::id(),
            "instance_id": "pix43-unit",
        },
        "max_frame_bytes": MAX_FRAME_BYTES,
        "capabilities": ["commands", "events"],
    }) else {
        unreachable!()
    };
    map
}

fn send_raw_hello(sock: &Path, params: Map<String, Value>) -> Envelope {
    let mut stream = UnixStream::connect(sock).expect("connect control.sock");
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("read timeout");
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .expect("write timeout");
    write_frame(
        &mut stream,
        &Envelope::Req {
            id: 1,
            method: "hello".to_owned(),
            params,
        },
        MAX_FRAME_BYTES,
    )
    .expect("write hello");
    read_frame(&mut stream, MAX_FRAME_BYTES).expect("read hello response")
}

#[test]
fn tier1_semver_negotiation_bounds_and_structured_errors() {
    let cfg = pixel_server_config();
    let snap = HelloSnapshot {
        theme_preset: ThemePreset::OwoBrass,
        config_rev: 1,
    };

    // Exact 2.0.0 match.
    let ok = negotiate_hello_params(
        hello_json(json!("2.0.0"), json!("2.0.0")),
        &cfg,
        "ses_0000000100000001".into(),
        snap.clone(),
    )
    .expect("exact 2.0.0 must succeed");
    assert_eq!(ok.protocol, PROTOCOL_NAME);
    assert_eq!(
        ok.negotiated_protocol_version,
        ProtocolVersion::new(2, 0, 0)
    );
    assert_eq!(ok.server_protocol_version, ProtocolVersion::new(2, 0, 0));
    assert_eq!(
        ok.server_min_protocol_version,
        ProtocolVersion::new(2, 0, 0)
    );
    assert_eq!(ok.protocol_compat, Some(ProtocolCompat::Current));

    // Minor downgrade within 2.x (client 2.3.0 min 2.0.0 vs server 2.0.0 min 2.0.0).
    let minor_ahead = negotiate_hello_params(
        hello_json(json!("2.3.0"), json!("2.0.0")),
        &cfg,
        "ses_0000000100000002".into(),
        snap.clone(),
    )
    .expect("2.3.0 with min 2.0.0 must downgrade to 2.0.0");
    assert_eq!(
        minor_ahead.negotiated_protocol_version,
        ProtocolVersion::new(2, 0, 0)
    );
    assert_eq!(
        minor_ahead.protocol_compat,
        Some(ProtocolCompat::MinorAhead)
    );

    // Minor behind within 2.x via canonical negotiate().
    let (neg_behind, compat_behind) = negotiate(
        ProtocolVersion::new(2, 0, 0),
        ProtocolVersion::new(2, 0, 0),
        ProtocolVersion::new(2, 2, 0),
        ProtocolVersion::new(2, 0, 0),
    )
    .expect("2.0.0 vs server 2.2.0 min 2.0.0");
    assert_eq!(neg_behind, ProtocolVersion::new(2, 0, 0));
    assert_eq!(compat_behind, ProtocolCompat::MinorBehind);

    // Incompatible majors 1.0.0 and 3.0.0 return structured UnsupportedVersionData.
    for bad_major in ["1.0.0", "3.0.0"] {
        let err = negotiate_hello_params(
            hello_json(json!(bad_major), json!(bad_major)),
            &cfg,
            "ses_0000000100000003".into(),
            snap.clone(),
        )
        .expect_err("incompatible major must fail");
        let obj = err.to_error_object();
        assert_eq!(obj.code, ErrorCode::UnsupportedVersion);
        let data = obj.data.expect("structured error.data required");
        assert_eq!(data["server_version"], PROTOCOL_VERSION_STR);
        assert_eq!(data["server_min_version"], MIN_PROTOCOL_VERSION_STR);
        assert_eq!(data["client_version"], bad_major);
        assert_eq!(data["upgrade_cmd"], "owo update");
    }

    // Legacy integer protocol_version: 1 fails closed with UnsupportedVersion + 1.0.0-legacy.
    let mut legacy = hello_json(json!(1), json!(1));
    legacy.remove("min_protocol_version");
    legacy.insert("min_version".into(), json!(1));
    let legacy_err =
        negotiate_hello_params(legacy, &cfg, "ses_0000000100000004".into(), snap.clone())
            .expect_err("legacy v1 integer must fail");
    let legacy_obj = legacy_err.to_error_object();
    assert_eq!(legacy_obj.code, ErrorCode::UnsupportedVersion);
    assert_eq!(
        legacy_obj.data.expect("legacy error.data")["client_version"],
        LEGACY_V1_VERSION_STR
    );

    // Inverted min_protocol_version > protocol_version fails with InvalidParams.
    let inv = negotiate_hello_params(
        hello_json(json!("2.0.0"), json!("2.1.0")),
        &cfg,
        "ses_0000000100000005".into(),
        snap.clone(),
    )
    .expect_err("inverted min > max must fail");
    assert_eq!(inv.error_code(), ErrorCode::InvalidParams);

    // Malformed SemVer strings fail closed with InvalidParams.
    for malformed in [
        "02.0.0",
        "2.00.0",
        "2.0",
        "2.0.0-alpha.1",
        "65536.0.0",
        "",
        "v2.0.0",
    ] {
        let err = negotiate_hello_params(
            hello_json(json!(malformed), json!("2.0.0")),
            &cfg,
            "ses_0000000100000006".into(),
            snap.clone(),
        )
        .expect_err("malformed SemVer must fail");
        assert_eq!(
            err.error_code(),
            ErrorCode::InvalidParams,
            "case {malformed}"
        );
    }

    // Legacy min_version smuggled alongside SemVer fails closed.
    let mut mixed = hello_json(json!("2.0.0"), json!("2.0.0"));
    mixed.insert("min_version".into(), json!(1));
    let mixed_err =
        negotiate_hello_params(mixed, &cfg, "ses_0000000100000007".into(), snap.clone())
            .expect_err("legacy min_version must be rejected");
    assert!(matches!(mixed_err, CtlError::InvalidParams(_)));

    // Canonical AbilityManifest passes owo-ctl validation.
    pixel_ability_manifest()
        .validate()
        .expect("pixel ability manifest must satisfy owo-ctl schema");
}

#[test]
fn tier2_live_uds_cli_daemon_and_mock_owod_advertise_semver_2_0_0() {
    let base = short_tmp_dir("t2-live");
    let state_dir = base.join("st");
    let workspace = base.join("ws");
    fs::create_dir_all(&workspace).expect("mkdir ws");
    let control_sock = state_dir.join("control.sock");
    let owod_sock = base.join("owod.sock");

    let hub_listener = bind_secure_unix_listener(&owod_sock).expect("bind mock owod");
    let saw_register = Arc::new(AtomicBool::new(false));
    let saw_reg_clone = Arc::clone(&saw_register);

    let hub_thread = thread::spawn(move || {
        let (mut stream, _addr) = hub_listener.accept().expect("accept pixeld");
        let _peer = verify_peer(&stream).expect("verify pixeld peer");

        match read_frame(&mut stream, MAX_FRAME_BYTES).expect("read hello") {
            Envelope::Req { id, method, params } => {
                assert_eq!(method, "hello");
                assert_eq!(params["protocol"], PROTOCOL_NAME);
                assert_eq!(params["protocol_version"], PROTOCOL_VERSION_STR);
                assert_eq!(params["min_protocol_version"], PROTOCOL_VERSION_STR);
                let res = HelloResult {
                    protocol: PROTOCOL_NAME.to_owned(),
                    negotiated_protocol_version: PROTOCOL_VERSION,
                    server_protocol_version: PROTOCOL_VERSION,
                    server_min_protocol_version: MIN_PROTOCOL_VERSION,
                    protocol_compat: Some(ProtocolCompat::Current),
                    daemon_version: "0.2.0".to_owned(),
                    session_id: "ses_000000010000000a".to_owned(),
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
                res.insert("registry_rev".into(), Value::from(1u64));
                write_frame(
                    &mut stream,
                    &Envelope::ResOk { id, result: res },
                    MAX_FRAME_BYTES,
                )
                .expect("write register ok");
            }
            other => panic!("expected register Req, got {other:?}"),
        }
    });

    let server = DaemonServer::bind(DaemonOptions {
        config: PixelConfig::default(),
        config_path: None,
        state_dir,
        control_socket_path: control_sock.clone(),
        owod_socket_path: Some(owod_sock),
        allowed_roots_override: Some(vec![workspace]),
        approval_requirements: owo_pixeld::policy::ApprovalRequirements::default(),
    })
    .expect("bind daemon");
    let state = server.state();
    let srv_handle = thread::spawn(move || server.serve().expect("serve"));

    // Wait for mock owod registration.
    let deadline = Instant::now() + Duration::from_secs(3);
    while !saw_register.load(Ordering::SeqCst) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        saw_register.load(Ordering::SeqCst),
        "pixeld must register with mock owod"
    );

    // Verify CLI command round-trip negotiates 2.0.0.
    let cli_out =
        invoke_daemon_command(&control_sock, "pix43-cli", "pixel.lock_status", Map::new())
            .expect("CLI invoke over 2.0.0");
    assert_eq!(cli_out["active"], Value::Bool(false));

    // Verify health.get & abilities.get advertise 2.0.0.
    let mut client = CtlClient::connect(&control_sock, Duration::from_secs(2)).expect("connect");
    let hello = HelloParams {
        protocol: PROTOCOL_NAME.to_owned(),
        protocol_version: PROTOCOL_VERSION,
        min_protocol_version: MIN_PROTOCOL_VERSION,
        spec_version: None,
        role: PeerRole::Client,
        client: ClientIdentity {
            service_id: Some("pixel".into()),
            version: "0.1.0".into(),
            pid: std::process::id(),
            instance_id: "pix43-client".into(),
        },
        max_frame_bytes: MAX_FRAME_BYTES as u32,
        capabilities: vec!["commands".into()],
    };
    let hello_res = client.handshake(&hello).expect("2.0.0 handshake");
    assert_eq!(hello_res.negotiated_protocol_version, PROTOCOL_VERSION);

    let health = client.call("health.get", Map::new()).expect("health.get");
    assert_eq!(health["daemon_protocol_version"], PROTOCOL_VERSION_STR);
    assert_eq!(
        health["daemon_min_protocol_version"],
        MIN_PROTOCOL_VERSION_STR
    );
    assert_eq!(
        health["services"][0]["protocol_version"],
        PROTOCOL_VERSION_STR
    );
    assert_eq!(
        health["services"][0]["negotiated_protocol_version"],
        PROTOCOL_VERSION_STR
    );
    assert_eq!(health["services"][0]["protocol_compat"], "current");

    let abilities = client
        .call("abilities.get", Map::new())
        .expect("abilities.get");
    assert_eq!(
        abilities["products"][0]["protocol_version"],
        PROTOCOL_VERSION_STR
    );
    assert_eq!(
        abilities["products"][0]["negotiated_protocol_version"],
        PROTOCOL_VERSION_STR
    );
    assert_eq!(abilities["products"][0]["protocol_compat"], "current");

    // Verify incompatible major 3.0.0 over live UDS returns structured UNSUPPORTED_VERSION.
    match send_raw_hello(&control_sock, hello_json(json!("3.0.0"), json!("3.0.0"))) {
        Envelope::ResErr { error, .. } => {
            assert_eq!(error.code, ErrorCode::UnsupportedVersion);
            let data = error.data.expect("structured error.data");
            assert_eq!(data["server_version"], PROTOCOL_VERSION_STR);
            assert_eq!(data["client_version"], "3.0.0");
        }
        other => panic!("expected ResErr for 3.0.0, got {other:?}"),
    }

    state.shutdown.store(true, Ordering::SeqCst);
    srv_handle.join().expect("join server");
    hub_thread.join().expect("join mock owod");
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn tier3_sim_owod_bridge_rejects_incompatible_major_then_recovers() {
    let base = short_tmp_dir("t3-sim");
    let state_dir = base.join("st");
    let control_sock = state_dir.join("control.sock");
    let owod_sock = base.join("owod.sock");

    let hub_listener = bind_secure_unix_listener(&owod_sock).expect("bind mock owod");
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_clone = Arc::clone(&attempts);
    let registered = Arc::new(AtomicBool::new(false));
    let reg_clone = Arc::clone(&registered);

    let hub_thread = thread::spawn(move || {
        // Attempt 1: incompatible major 3.0.0 HelloResult (client must reject!).
        {
            let (mut stream, _) = hub_listener.accept().expect("accept #1");
            let _ = verify_peer(&stream).expect("peer #1");
            let Envelope::Req { id, method, .. } =
                read_frame(&mut stream, MAX_FRAME_BYTES).expect("read hello #1")
            else {
                panic!("expected hello req");
            };
            assert_eq!(method, "hello");
            attempts_clone.fetch_add(1, Ordering::SeqCst);
            let skewed = HelloResult {
                protocol: PROTOCOL_NAME.to_owned(),
                negotiated_protocol_version: ProtocolVersion::new(3, 0, 0),
                server_protocol_version: ProtocolVersion::new(3, 0, 0),
                server_min_protocol_version: ProtocolVersion::new(3, 0, 0),
                protocol_compat: Some(ProtocolCompat::Incompatible),
                daemon_version: "3.0.0".to_owned(),
                session_id: "ses_000000010000000b".to_owned(),
                max_frame_bytes: MAX_FRAME_BYTES as u32,
                ping_interval_ms: PING_INTERVAL_MS,
                idle_timeout_ms: LIVENESS_TIMEOUT_MS,
                capabilities: vec!["registry".into()],
                snapshot: HelloSnapshot {
                    theme_preset: ThemePreset::OwoBrass,
                    config_rev: 1,
                },
            };
            let Value::Object(res_map) = serde_json::to_value(skewed).expect("encode skewed")
            else {
                unreachable!()
            };
            let _ = write_frame(
                &mut stream,
                &Envelope::ResOk {
                    id,
                    result: res_map,
                },
                MAX_FRAME_BYTES,
            );
        }

        // Attempt 2: server explicitly returns UNSUPPORTED_VERSION.
        {
            let (mut stream, _) = hub_listener.accept().expect("accept #2");
            let _ = verify_peer(&stream).expect("peer #2");
            let Envelope::Req { id, .. } =
                read_frame(&mut stream, MAX_FRAME_BYTES).expect("read hello #2")
            else {
                panic!("expected hello req");
            };
            attempts_clone.fetch_add(1, Ordering::SeqCst);
            let err_obj = CtlError::UnsupportedVersion(UnsupportedVersionData::new(
                "3.0.0", "3.0.0", "2.0.0",
            ))
            .to_error_object();
            let _ = write_frame(
                &mut stream,
                &Envelope::ResErr { id, error: err_obj },
                MAX_FRAME_BYTES,
            );
        }

        // Attempt 3: server upgrades/aligns to 2.0.0 -> bridge registers cleanly.
        {
            let (mut stream, _) = hub_listener.accept().expect("accept #3");
            let _ = verify_peer(&stream).expect("peer #3");
            let Envelope::Req { id, .. } =
                read_frame(&mut stream, MAX_FRAME_BYTES).expect("read hello #3")
            else {
                panic!("expected hello req");
            };
            attempts_clone.fetch_add(1, Ordering::SeqCst);
            let ok = HelloResult {
                protocol: PROTOCOL_NAME.to_owned(),
                negotiated_protocol_version: PROTOCOL_VERSION,
                server_protocol_version: PROTOCOL_VERSION,
                server_min_protocol_version: MIN_PROTOCOL_VERSION,
                protocol_compat: Some(ProtocolCompat::Current),
                daemon_version: "0.2.0".to_owned(),
                session_id: "ses_000000010000000c".to_owned(),
                max_frame_bytes: MAX_FRAME_BYTES as u32,
                ping_interval_ms: PING_INTERVAL_MS,
                idle_timeout_ms: LIVENESS_TIMEOUT_MS,
                capabilities: vec!["registry".into()],
                snapshot: HelloSnapshot {
                    theme_preset: ThemePreset::OwoBrass,
                    config_rev: 1,
                },
            };
            let Value::Object(res_map) = serde_json::to_value(ok).expect("encode ok") else {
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
            .expect("write hello #3 ok");

            let Envelope::Req { id, method, .. } =
                read_frame(&mut stream, MAX_FRAME_BYTES).expect("read register #3")
            else {
                panic!("expected register req");
            };
            assert_eq!(method, "register");
            let mut res = Map::new();
            res.insert("registered".into(), Value::Bool(true));
            res.insert("service_id".into(), Value::String("pixel".into()));
            res.insert("registry_rev".into(), Value::from(1u64));
            write_frame(
                &mut stream,
                &Envelope::ResOk { id, result: res },
                MAX_FRAME_BYTES,
            )
            .expect("write register #3 ok");
            reg_clone.store(true, Ordering::SeqCst);
        }
    });

    let server = DaemonServer::bind(DaemonOptions {
        config: PixelConfig::default(),
        config_path: None,
        state_dir,
        control_socket_path: control_sock.clone(),
        owod_socket_path: Some(owod_sock),
        allowed_roots_override: Some(vec![base.clone()]),
        approval_requirements: owo_pixeld::policy::ApprovalRequirements::default(),
    })
    .expect("bind daemon");
    let state = server.state();
    let srv_handle = thread::spawn(move || server.serve().expect("serve"));

    let deadline = Instant::now() + Duration::from_secs(5);
    while !registered.load(Ordering::SeqCst) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(attempts.load(Ordering::SeqCst), 3);
    assert!(registered.load(Ordering::SeqCst));

    // Also verify client handshake rejects a server returning wrong protocol name.
    let bad_sock = base.join("bad-proto.sock");
    let bad_listener = bind_secure_unix_listener(&bad_sock).expect("bind bad proto");
    let bad_thread = thread::spawn(move || {
        let (mut stream, _) = bad_listener.accept().expect("accept bad");
        let Envelope::Req { id, .. } = read_frame(&mut stream, MAX_FRAME_BYTES).expect("read")
        else {
            panic!("expected req");
        };
        let mut res = Map::new();
        res.insert("protocol".into(), json!("not-owo-ctl"));
        res.insert("negotiated_protocol_version".into(), json!("2.0.0"));
        res.insert("server_protocol_version".into(), json!("2.0.0"));
        res.insert("server_min_protocol_version".into(), json!("2.0.0"));
        res.insert("daemon_version".into(), json!("0.1.0"));
        res.insert("session_id".into(), json!("ses_000000010000000d"));
        res.insert("max_frame_bytes".into(), json!(MAX_FRAME_BYTES));
        res.insert("ping_interval_ms".into(), json!(PING_INTERVAL_MS));
        res.insert("idle_timeout_ms".into(), json!(LIVENESS_TIMEOUT_MS));
        res.insert("capabilities".into(), json!(["commands"]));
        res.insert(
            "snapshot".into(),
            json!({ "theme_preset": "owo_brass", "config_rev": 1 }),
        );
        let _ = write_frame(
            &mut stream,
            &Envelope::ResOk { id, result: res },
            MAX_FRAME_BYTES,
        );
    });
    let mut bad_client = CtlClient::connect(&bad_sock, Duration::from_secs(2)).expect("connect");
    let hello = HelloParams {
        protocol: PROTOCOL_NAME.to_owned(),
        protocol_version: PROTOCOL_VERSION,
        min_protocol_version: MIN_PROTOCOL_VERSION,
        spec_version: None,
        role: PeerRole::Client,
        client: ClientIdentity {
            service_id: Some("pixel".into()),
            version: "0.1.0".into(),
            pid: std::process::id(),
            instance_id: "bad-proto-client".into(),
        },
        max_frame_bytes: MAX_FRAME_BYTES as u32,
        capabilities: vec!["commands".into()],
    };
    let err = bad_client
        .handshake(&hello)
        .expect_err("wrong server protocol must fail closed");
    assert!(matches!(
        err,
        DaemonError::InvalidParams(_) | DaemonError::InvalidFrame(_)
    ));
    bad_thread.join().expect("join bad server");

    state.shutdown.store(true, Ordering::SeqCst);
    srv_handle.join().expect("join server");
    hub_thread.join().expect("join hub");
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn tier4_fuzz_hello_semver_fields_fail_closed_zero_leaks() {
    let base = short_tmp_dir("t4-semver");
    let state_dir = base.join("st");
    let control_sock = state_dir.join("control.sock");

    let server = DaemonServer::bind(DaemonOptions {
        config: PixelConfig::default(),
        config_path: None,
        state_dir,
        control_socket_path: control_sock.clone(),
        owod_socket_path: None,
        allowed_roots_override: Some(vec![base.clone()]),
        approval_requirements: owo_pixeld::policy::ApprovalRequirements::default(),
    })
    .expect("bind daemon");
    let state = server.state();
    let srv_handle = thread::spawn(move || server.serve().expect("serve"));

    // 1. Invalid UTF-8 raw frame must be dropped cleanly without crashing daemon.
    {
        let mut raw = UnixStream::connect(&control_sock).expect("connect raw");
        let bad_utf8: [u8; 8] = [0, 0, 0, 4, 0xFF, 0xFE, 0xFD, 0xFC];
        let _ = raw.write_all(&bad_utf8);
        let _ = raw.flush();
    }

    // 2. Fuzz adversarial SemVer strings, leading zeros, huge numbers, inverted ranges, legacy fields.
    let cases: Vec<(Map<String, Value>, ErrorCode)> = vec![
        (
            hello_json(json!("02.0.0"), json!("2.0.0")),
            ErrorCode::InvalidParams,
        ),
        (
            hello_json(json!("2.00.0"), json!("2.0.0")),
            ErrorCode::InvalidParams,
        ),
        (
            hello_json(json!("2.0.00"), json!("2.0.0")),
            ErrorCode::InvalidParams,
        ),
        (
            hello_json(json!("65536.0.0"), json!("2.0.0")),
            ErrorCode::InvalidParams,
        ),
        (
            hello_json(json!("999999999999999999.0.0"), json!("2.0.0")),
            ErrorCode::InvalidParams,
        ),
        (
            hello_json(json!("2.0.0-alpha"), json!("2.0.0")),
            ErrorCode::InvalidParams,
        ),
        (
            hello_json(json!("2.0.0+build"), json!("2.0.0")),
            ErrorCode::InvalidParams,
        ),
        (
            hello_json(json!("2.0"), json!("2.0.0")),
            ErrorCode::InvalidParams,
        ),
        (
            hello_json(json!(""), json!("2.0.0")),
            ErrorCode::InvalidParams,
        ),
        (
            hello_json(json!("2.0.0"), json!("2.1.0")),
            ErrorCode::InvalidParams,
        ),
        (
            hello_json(json!(2), json!("2.0.0")),
            ErrorCode::InvalidParams,
        ),
        (
            hello_json(json!("1.0.0"), json!("1.0.0")),
            ErrorCode::UnsupportedVersion,
        ),
        (
            hello_json(json!("3.0.0"), json!("3.0.0")),
            ErrorCode::UnsupportedVersion,
        ),
        (
            hello_json(json!("0.0.0"), json!("0.0.0")),
            ErrorCode::UnsupportedVersion,
        ),
    ];

    for (params, expected_code) in cases {
        match send_raw_hello(&control_sock, params) {
            Envelope::ResErr {
                error: ErrorObject { code, .. },
                ..
            } => assert_eq!(code, expected_code),
            other => panic!("expected ResErr({expected_code:?}), got {other:?}"),
        }
    }

    // 3. Smuggled legacy min_version field rejected fail-closed.
    let mut smuggled = hello_json(json!("2.0.0"), json!("2.0.0"));
    smuggled.insert("min_version".into(), json!(1));
    match send_raw_hello(&control_sock, smuggled) {
        Envelope::ResErr { error, .. } => assert_eq!(error.code, ErrorCode::InvalidParams),
        other => panic!("expected InvalidParams for legacy min_version, got {other:?}"),
    }

    // 4. Daemon stays healthy with zero leaked connections after fuzzing.
    let cli_out =
        invoke_daemon_command(&control_sock, "post-fuzz", "pixel.lock_status", Map::new())
            .expect("daemon must remain healthy after hello fuzzing");
    assert_eq!(cli_out["active"], Value::Bool(false));

    let drain_deadline = Instant::now() + Duration::from_secs(2);
    while state.active_connections.load(Ordering::SeqCst) != 0 && Instant::now() < drain_deadline {
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(state.active_connections.load(Ordering::SeqCst), 0);

    state.shutdown.store(true, Ordering::SeqCst);
    srv_handle.join().expect("join server");
    let _ = fs::remove_dir_all(&base);
}
