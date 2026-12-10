//! 4-tier verification suite for `#69` (`[LOG-03]`):
//! - Tier 1 (Unit): `owo.toml` `[logging]` parsing, level precedence (`OWO_LOG` > `logging.services.pixel` > `logging.level` > `info`), JSONL schema compliance, `ADR-0002` redaction.
//! - Tier 2 (Integration): Live `DaemonServer` JSONL emission (`0700` dir / `0600` file), RPC dispatch & error logging, EventHub subscriber lifecycle & eviction logging, live `set_level()` reload via `owod` `config.changed` AND standalone `owo.toml` watcher.
//! - Tier 3 (Sim): Deterministic level-transition state machine (`info -> debug -> trace -> warn -> error -> off -> info`).
//! - Tier 4 (Fuzz/Adversarial): Symlinked/malformed/oversized `owo.toml`, symlinked `pixel.jsonl`, group-writable log dir, `ADR-0002` secret redaction at `trace`.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use owo_ctl::logging::{LogLevel, LoggerConfig, OwoLogger, REDACTED};
use owo_pixeld::config::PixelConfig;
use owo_pixeld::control::{DaemonOptions, DaemonServer, pixel_server_config};
use owo_pixeld::ctl::{
    ClientIdentity, CtlClient, Envelope, HelloParams, HelloSnapshot, MAX_FRAME_BYTES,
    MIN_PROTOCOL_VERSION, PROTOCOL_NAME, PROTOCOL_VERSION, PeerRole, ThemePreset,
    negotiate_hello_params, read_frame, write_frame,
};
use owo_pixeld::logging::{
    OwoLoggingSettings, load_owo_logging_settings, parse_owo_logging_toml,
    reload_level_from_owo_config,
};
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
    // Keep path short so AF_UNIX sun_path stays well under 103 bytes on macOS /var/folders/.../T.
    let dir = root.join(format!("p69-{tag}-{:x}", nanos & 0xFFFF_FFFF));
    fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

fn read_jsonl_records(path: &Path) -> Vec<Value> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    raw.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<Value>(l).expect("valid JSONL line"))
        .collect()
}

fn assert_valid_jsonl_record(rec: &Value) {
    let obj = rec.as_object().expect("JSONL record must be object");
    let ts = obj
        .get("ts")
        .and_then(Value::as_str)
        .expect("record must have string ts");
    assert!(
        ts.ends_with('Z') && ts.contains('T') && ts.len() >= 20,
        "ts must be RFC3339 UTC: {ts}"
    );
    let level = obj
        .get("level")
        .and_then(Value::as_str)
        .expect("record must have string level");
    assert!(
        matches!(level, "trace" | "debug" | "info" | "warn" | "error"),
        "invalid level: {level}"
    );
    assert_eq!(
        obj.get("service").and_then(Value::as_str),
        Some("pixel"),
        "service must be 'pixel'"
    );
    let target = obj
        .get("target")
        .and_then(Value::as_str)
        .expect("record must have string target");
    assert!(!target.is_empty(), "target must be non-empty");
    let event = obj
        .get("event")
        .and_then(Value::as_str)
        .expect("record must have string event");
    assert!(!event.is_empty(), "event must be non-empty");
    assert!(
        obj.get("fields").and_then(Value::as_object).is_some(),
        "record must have object fields"
    );
}

fn connect_client(sock: &Path) -> CtlClient {
    let mut client =
        CtlClient::connect(sock, Duration::from_secs(2)).expect("connect to control.sock");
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
            instance_id: format!("log03_test_{}", std::process::id()),
        },
        max_frame_bytes: MAX_FRAME_BYTES as u32,
        capabilities: vec!["events".into(), "commands".into(), "health".into()],
    };
    client.handshake(&hello).expect("hello handshake");
    client
}

fn wait_until(timeout: Duration, mut pred: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if pred() {
            return true;
        }
        thread::sleep(Duration::from_millis(15));
    }
    pred()
}

// ============================================================================
// Tier 1: Unit Tests (Parsing, Precedence, JSONL Schema, ADR-0002 Redaction)
// ============================================================================

#[test]
fn tier1_parse_owo_logging_toml_and_precedence() {
    let raw = r#"
schema_version = 1

[logging]
level = "warn"
max_file_mb = 25
max_rotated_files = 8

[logging.services]
pixel = "debug"
mux = "trace"
"#;
    let parsed = parse_owo_logging_toml(raw).expect("parse valid owo.toml");
    assert_eq!(parsed.level, LogLevel::Warn);
    assert_eq!(parsed.pixel_level, Some(LogLevel::Debug));
    assert_eq!(parsed.max_file_mb, 25);
    assert_eq!(parsed.max_rotated_files, 8);

    // Runtime OWO_LOG precedence: env_override wins over configured level & set_level()
    let dir = unique_tmp_dir("t1-prec");
    let logger_with_env = OwoLogger::new(LoggerConfig {
        service: "pixel".into(),
        level: parsed.pixel_level.unwrap_or(parsed.level),
        log_dir: Some(dir.join("logs")),
        max_file_bytes: 1024 * 1024,
        max_rotated_files: 2,
        env_override: Some(LogLevel::Trace),
    })
    .expect("construct logger with env override");
    assert_eq!(logger_with_env.level(), LogLevel::Debug);
    assert_eq!(logger_with_env.effective_level(), LogLevel::Trace);
    logger_with_env.set_level(LogLevel::Warn);
    assert_eq!(logger_with_env.level(), LogLevel::Warn);
    assert_eq!(logger_with_env.effective_level(), LogLevel::Trace);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tier1_missing_owo_toml_returns_defaults() {
    let dir = unique_tmp_dir("t1-missing");
    let missing = dir.join("owo.toml");
    let loaded = load_owo_logging_settings(&missing).expect("missing file defaults cleanly");
    assert_eq!(loaded, OwoLoggingSettings::default());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tier1_jsonl_schema_and_adr0002_redaction() {
    let dir = unique_tmp_dir("t1-redact");
    let log_dir = dir.join("logs");
    let logger = OwoLogger::new(LoggerConfig {
        service: "pixel".into(),
        level: LogLevel::Debug,
        log_dir: Some(log_dir.clone()),
        max_file_bytes: 1024 * 1024,
        max_rotated_files: 3,
        env_override: None,
    })
    .expect("construct logger");

    let mut fields = Map::new();
    fields.insert("command".into(), Value::String("pixel.document_new".into()));
    fields.insert("token".into(), Value::String("super-secret-tok".into()));
    fields.insert("api_key".into(), Value::String("key-123".into()));
    fields.insert("clipboard".into(), Value::String("private text".into()));
    let fake_bearer = ["Bearer ", "secret_abc_123"].concat();
    fields.insert("note".into(), Value::String(fake_bearer));

    logger
        .log(LogLevel::Debug, "pixel::rpc", "rpc.dispatch", fields)
        .expect("emit log");

    let dir_mode = fs::metadata(&log_dir).unwrap().permissions().mode() & 0o777;
    assert_eq!(dir_mode, 0o700);
    let file_mode = fs::metadata(logger.log_path())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(file_mode, 0o600);

    let recs = read_jsonl_records(&logger.log_path());
    assert_eq!(recs.len(), 1);
    assert_valid_jsonl_record(&recs[0]);
    let f = recs[0]["fields"].as_object().unwrap();
    assert_eq!(f["command"], "pixel.document_new");
    for key in ["token", "api_key", "clipboard", "note"] {
        assert_eq!(f[key], REDACTED, "key '{key}' must be redacted");
    }

    let _ = fs::remove_dir_all(&dir);
}

// ============================================================================
// Tier 2: Integration Tests (DaemonServer JSONL, owod config.changed, standalone watcher)
// ============================================================================

#[test]
fn tier2_daemon_emits_structured_jsonl_and_reloads_via_standalone_watcher() {
    let dir = unique_tmp_dir("t2s");
    let state_dir = dir.join("s");
    let sock_path = dir.join("c.sock");
    let log_dir = dir.join("logs");
    let owo_cfg_dir = dir.join("cfg");
    fs::create_dir_all(&owo_cfg_dir).unwrap();
    let owo_toml = owo_cfg_dir.join("owo.toml");
    fs::write(
        &owo_toml,
        "schema_version = 1\n\n[logging]\nlevel = \"info\"\n",
    )
    .unwrap();

    let logger = Arc::new(
        OwoLogger::new(LoggerConfig {
            service: "pixel".into(),
            level: LogLevel::Info,
            log_dir: Some(log_dir.clone()),
            max_file_bytes: 1024 * 1024,
            max_rotated_files: 3,
            env_override: None,
        })
        .expect("create logger"),
    );

    let server = DaemonServer::bind(DaemonOptions {
        config: PixelConfig::default(),
        config_path: None,
        state_dir,
        control_socket_path: sock_path.clone(),
        owod_socket_path: None,
        allowed_roots_override: Some(vec![dir.clone()]),
        approval_requirements: ApprovalRequirements::default(),
    })
    .expect("bind server")
    .with_logger(Arc::clone(&logger))
    .expect("attach logger")
    .with_owo_config_path(owo_toml.clone())
    .expect("attach owo.toml path");

    let state = server.state();
    let handle = thread::spawn(move || server.serve());

    // Wait for daemon.started record at info level
    assert!(
        wait_until(Duration::from_secs(2), || {
            read_jsonl_records(&logger.log_path())
                .iter()
                .any(|r| r["event"] == "daemon.started")
        }),
        "expected daemon.started record"
    );

    // At Info level, Debug RPC dispatch should be filtered out, while Warn RPC error is logged.
    let mut client = connect_client(&sock_path);
    let _ = client.call("unknown.method", Map::new());

    assert!(
        wait_until(Duration::from_secs(2), || {
            read_jsonl_records(&logger.log_path())
                .iter()
                .any(|r| r["event"] == "rpc.error")
        }),
        "expected rpc.error warn record at info level"
    );
    let before_recs = read_jsonl_records(&logger.log_path());
    assert!(
        !before_recs.iter().any(|r| r["level"] == "debug"),
        "no debug records should exist before live reload"
    );

    // Update owo.toml in standalone mode (no owod) -> watcher must live-reload to debug!
    fs::write(
        &owo_toml,
        "schema_version = 1\n\n[logging]\nlevel = \"info\"\n\n[logging.services]\npixel = \"debug\"\n",
    )
    .unwrap();

    assert!(
        wait_until(Duration::from_secs(3), || logger.level() == LogLevel::Debug),
        "standalone watcher must hot-reload logger level to debug without restart"
    );

    // Now invoke a valid command and subscribe/unsubscribe to verify debug records are emitted.
    let mut sub_params = Map::new();
    sub_params.insert("topics".into(), json!(["pixel.*"]));
    client
        .call("event.subscribe", sub_params)
        .expect("subscribe");

    let mut cmd_params = Map::new();
    cmd_params.insert("command".into(), json!("pixel.doc_create"));
    cmd_params.insert("arguments".into(), json!({ "width": 8, "height": 8 }));
    client
        .call("command.invoke", cmd_params)
        .expect("doc_create");

    assert!(
        wait_until(Duration::from_secs(2), || {
            let recs = read_jsonl_records(&logger.log_path());
            recs.iter().any(|r| r["event"] == "logging.level_reloaded")
                && recs
                    .iter()
                    .any(|r| r["event"] == "rpc.dispatch" && r["level"] == "debug")
                && recs.iter().any(|r| r["event"] == "event_hub.subscribed")
        }),
        "expected level_reloaded, debug rpc.dispatch, and event_hub.subscribed records"
    );

    // Raising level above Info (to Warn) must still audit logging.level_reloaded before filtering.
    fs::write(
        &owo_toml,
        "schema_version = 1\n\n[logging]\nlevel = \"warn\"\n",
    )
    .unwrap();
    assert!(
        wait_until(Duration::from_secs(3), || logger.level() == LogLevel::Warn),
        "standalone watcher must hot-reload logger level to warn"
    );
    assert!(
        wait_until(Duration::from_secs(2), || {
            read_jsonl_records(&logger.log_path()).iter().any(|r| {
                r["event"] == "logging.level_reloaded" && r["fields"]["new_level"] == "warn"
            })
        }),
        "transition to warn must emit logging.level_reloaded before raising filter"
    );

    // Lagged EventHub subscriber eviction emits structured event_hub.subscriber_evicted.
    let (tx, _rx) = std::sync::mpsc::sync_channel(1);
    state
        .hub
        .subscribe(999, &["pixel.*".into()], tx)
        .expect("subscribe slow sync client");
    for _ in 0..2 {
        let mut p = Map::new();
        p.insert("command".into(), json!("pixel.doc_create"));
        p.insert("arguments".into(), json!({ "width": 8, "height": 8 }));
        client.call("command.invoke", p).expect("doc_create");
    }
    assert!(
        wait_until(Duration::from_secs(2), || {
            read_jsonl_records(&logger.log_path()).iter().any(|r| {
                r["event"] == "event_hub.subscriber_evicted" && r["fields"]["reason"] == "lagged"
            })
        }),
        "expected event_hub.subscriber_evicted warn record"
    );

    drop(client);
    state.shutdown.store(true, Ordering::SeqCst);
    let _ = handle.join();

    // Validate every emitted JSONL record conforms to policies/logging.md §3.2
    let all_recs = read_jsonl_records(&logger.log_path());
    assert!(!all_recs.is_empty());
    for rec in &all_recs {
        assert_valid_jsonl_record(rec);
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tier2_owod_config_changed_notification_reloads_level_live() {
    let dir = unique_tmp_dir("t2o");
    let state_dir = dir.join("s");
    let sock_path = dir.join("c.sock");
    let owod_sock = dir.join("o.sock");
    let log_dir = dir.join("logs");
    let owo_cfg_dir = dir.join("cfg");
    fs::create_dir_all(&owo_cfg_dir).unwrap();
    let owo_toml = owo_cfg_dir.join("owo.toml");
    fs::write(
        &owo_toml,
        "schema_version = 1\n\n[logging]\nlevel = \"info\"\n",
    )
    .unwrap();

    let logger = Arc::new(
        OwoLogger::new(LoggerConfig {
            service: "pixel".into(),
            level: LogLevel::Info,
            log_dir: Some(log_dir.clone()),
            max_file_bytes: 1024 * 1024,
            max_rotated_files: 3,
            env_override: None,
        })
        .expect("create logger"),
    );

    // Spawn mock owod server that performs hello + register, updates owo.toml, and pushes config.changed.
    let listener = UnixListener::bind(&owod_sock).expect("bind mock owod.sock");
    let owo_toml_for_mock = owo_toml.clone();
    let mock_owod = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept pixeld");
        stream.set_read_timeout(Some(Duration::from_secs(3))).ok();
        stream.set_write_timeout(Some(Duration::from_secs(3))).ok();

        // 1. hello
        let env = read_frame(&mut stream, MAX_FRAME_BYTES).expect("read hello");
        if let Envelope::Req { id, params, .. } = env {
            let res = negotiate_hello_params(
                params,
                &pixel_server_config(),
                "ses_0000000100000001".into(),
                HelloSnapshot {
                    theme_preset: ThemePreset::OwoBrass,
                    config_rev: 1,
                },
            )
            .expect("negotiate hello");
            let Value::Object(map) = serde_json::to_value(res).unwrap() else {
                panic!("hello result object");
            };
            write_frame(
                &mut stream,
                &Envelope::ResOk { id, result: map },
                MAX_FRAME_BYTES,
            )
            .expect("write hello ok");
        }
        // 2. register
        let env = read_frame(&mut stream, MAX_FRAME_BYTES).expect("read register");
        if let Envelope::Req { id, .. } = env {
            let mut map = Map::new();
            map.insert("registered".into(), json!(true));
            write_frame(
                &mut stream,
                &Envelope::ResOk { id, result: map },
                MAX_FRAME_BYTES,
            )
            .expect("write register ok");
        }
        // 3. Write new owo.toml with services.pixel = "trace" and send config.changed notification
        fs::write(
            &owo_toml_for_mock,
            "schema_version = 1\n\n[logging]\nlevel = \"warn\"\n\n[logging.services]\npixel = \"trace\"\n",
        )
        .unwrap();
        let mut params = Map::new();
        params.insert("file".into(), json!("owo.toml"));
        params.insert("generation".into(), json!(2));
        params.insert("blake3".into(), json!("0".repeat(64)));
        params.insert("changed_keys".into(), json!(["logging.services.pixel"]));
        write_frame(
            &mut stream,
            &Envelope::Notify {
                method: "config.changed".into(),
                params,
                seq: Some(1),
                ts_ms: Some(1_700_000_000_000),
            },
            MAX_FRAME_BYTES,
        )
        .expect("write config.changed notify");

        thread::sleep(Duration::from_millis(300));
    });

    let server = DaemonServer::bind(DaemonOptions {
        config: PixelConfig::default(),
        config_path: None,
        state_dir,
        control_socket_path: sock_path,
        owod_socket_path: Some(owod_sock),
        allowed_roots_override: Some(vec![dir.clone()]),
        approval_requirements: ApprovalRequirements::default(),
    })
    .expect("bind server")
    .with_logger(Arc::clone(&logger))
    .expect("attach logger")
    .with_owo_config_path(owo_toml)
    .expect("attach owo.toml path");

    let state = server.state();
    let handle = thread::spawn(move || server.serve());

    assert!(
        wait_until(Duration::from_secs(3), || logger.level() == LogLevel::Trace),
        "owod config.changed must hot-reload logger level to trace"
    );

    state.shutdown.store(true, Ordering::SeqCst);
    let _ = handle.join();
    let _ = mock_owod.join();

    let recs = read_jsonl_records(&logger.log_path());
    assert!(
        recs.iter().any(|r| r["event"] == "logging.level_reloaded"
            && r["fields"]["source"] == "owod_config_changed"),
        "expected logging.level_reloaded from owod_config_changed, got: {recs:?}"
    );
    for rec in &recs {
        assert_valid_jsonl_record(rec);
    }

    let _ = fs::remove_dir_all(&dir);
}

// ============================================================================
// Tier 3: Deterministic Simulation (Level Transition Matrix)
// ============================================================================

#[test]
fn tier3_sim_level_transition_filtering_matrix() {
    let dir = unique_tmp_dir("t3-sim");
    let log_dir = dir.join("logs");
    let logger = OwoLogger::new(LoggerConfig {
        service: "pixel".into(),
        level: LogLevel::Info,
        log_dir: Some(log_dir),
        max_file_bytes: 1024 * 1024,
        max_rotated_files: 2,
        env_override: None,
    })
    .expect("create logger");

    let all_levels = [
        LogLevel::Trace,
        LogLevel::Debug,
        LogLevel::Info,
        LogLevel::Warn,
        LogLevel::Error,
    ];
    let schedule = [
        (LogLevel::Info, 3usize),
        (LogLevel::Debug, 4usize),
        (LogLevel::Trace, 5usize),
        (LogLevel::Warn, 2usize),
        (LogLevel::Error, 1usize),
        (LogLevel::Off, 0usize),
        (LogLevel::Info, 3usize),
    ];

    let mut expected_total = 0usize;
    for (step_idx, &(active_level, expected_delta)) in schedule.iter().enumerate() {
        logger.set_level(active_level);
        for &rec_level in &all_levels {
            let mut fields = Map::new();
            fields.insert("step".into(), json!(step_idx));
            logger
                .log(rec_level, "pixel::sim", "sim.probe", fields)
                .expect("emit sim record");
        }
        expected_total += expected_delta;
        let actual = read_jsonl_records(&logger.log_path()).len();
        assert_eq!(
            actual, expected_total,
            "step {step_idx} at level {active_level:?} expected {expected_total} records, got {actual}"
        );
    }

    let _ = fs::remove_dir_all(&dir);
}

// ============================================================================
// Tier 4: Fuzz / Adversarial (Symlinks, Malformed/Oversized Config, Perms)
// ============================================================================

#[test]
fn tier4_adversarial_symlink_malformed_and_oversized_configs_fail_closed() {
    let dir = unique_tmp_dir("t4-adv");

    // 1. Symlinked owo.toml is rejected safely and preserves previous logger level.
    let target = dir.join("real.toml");
    fs::write(
        &target,
        "schema_version = 1\n[logging]\nlevel = \"trace\"\n",
    )
    .unwrap();
    let sym_cfg = dir.join("sym-owo.toml");
    symlink(&target, &sym_cfg).unwrap();
    assert!(load_owo_logging_settings(&sym_cfg).is_err());

    let log_dir = dir.join("logs");
    let logger = OwoLogger::new(LoggerConfig {
        service: "pixel".into(),
        level: LogLevel::Warn,
        log_dir: Some(log_dir.clone()),
        max_file_bytes: 1024 * 1024,
        max_rotated_files: 2,
        env_override: None,
    })
    .expect("create logger");
    assert!(reload_level_from_owo_config(&logger, &sym_cfg, "test_symlink").is_none());
    assert_eq!(logger.level(), LogLevel::Warn);

    // 2. Malformed TOML is rejected safely and preserves previous logger level.
    let bad_toml = dir.join("bad.toml");
    fs::write(&bad_toml, "[logging\nlevel = \"debug").unwrap();
    assert!(load_owo_logging_settings(&bad_toml).is_err());
    assert!(reload_level_from_owo_config(&logger, &bad_toml, "test_malformed").is_none());
    assert_eq!(logger.level(), LogLevel::Warn);

    // 3. Oversized owo.toml (> 64 KiB) is rejected safely.
    let huge_toml = dir.join("huge.toml");
    fs::write(&huge_toml, "#".repeat(70_000)).unwrap();
    assert!(load_owo_logging_settings(&huge_toml).is_err());

    // 4. Symlinked pixel.jsonl is refused (O_NOFOLLOW) and victim file is untouched.
    let victim = dir.join("victim.txt");
    fs::write(&victim, "untouched").unwrap();
    let sym_log_dir = dir.join("sym_logs");
    fs::create_dir_all(&sym_log_dir).unwrap();
    fs::set_permissions(&sym_log_dir, fs::Permissions::from_mode(0o700)).unwrap();
    symlink(&victim, sym_log_dir.join("pixel.jsonl")).unwrap();
    let sym_logger = OwoLogger::new(LoggerConfig {
        service: "pixel".into(),
        level: LogLevel::Info,
        log_dir: Some(sym_log_dir.clone()),
        max_file_bytes: 1024,
        max_rotated_files: 2,
        env_override: None,
    })
    .expect("create sym logger");
    assert!(
        sym_logger
            .log(LogLevel::Info, "pixel::test", "test.symlink", Map::new())
            .is_err()
    );
    assert_eq!(fs::read_to_string(&victim).unwrap(), "untouched");

    // 5. Group-writable log dir (0o770) is rejected fail-closed.
    fs::remove_file(sym_log_dir.join("pixel.jsonl")).unwrap();
    fs::set_permissions(&sym_log_dir, fs::Permissions::from_mode(0o770)).unwrap();
    assert!(
        sym_logger
            .log(LogLevel::Info, "pixel::test", "test.perms", Map::new())
            .is_err()
    );

    // 6. ADR-0002 redaction holds even at Trace level.
    logger.set_level(LogLevel::Trace);
    let mut secret_fields = Map::new();
    secret_fields.insert("password".into(), json!("hunter2"));
    secret_fields.insert("transcript".into(), json!("private speech"));
    let fake_gh = ["ghp", "_abcdefghijklmnopqrstuvwxyz1234"].concat();
    secret_fields.insert("context".into(), json!(fake_gh));
    logger
        .log(
            LogLevel::Trace,
            "pixel::trace",
            "trace.probe",
            secret_fields,
        )
        .expect("emit trace record");
    let trace_recs = read_jsonl_records(&logger.log_path());
    let trace_rec = trace_recs
        .iter()
        .find(|r| r["event"] == "trace.probe")
        .expect("trace record present");
    assert_eq!(trace_rec["fields"]["password"], REDACTED);
    assert_eq!(trace_rec["fields"]["transcript"], REDACTED);
    assert_eq!(trace_rec["fields"]["context"], REDACTED);

    let _ = fs::remove_dir_all(&dir);
}
