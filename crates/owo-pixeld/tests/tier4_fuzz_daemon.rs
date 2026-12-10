//! Tier 4 (Agent Fuzzing) verification for PIX-10 (`owo-pixeld`).
//! 10k+ concurrent client ops + disconnect/reconnect storms + malformed/oversized frames
//! + path traversal probes + takeover-lock race attempts with zero panics or leaked locks.

#![cfg(unix)]

use std::fs;
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant};

use owo_pixeld::config::PixelConfig;
use owo_pixeld::control::{DaemonOptions, DaemonServer, write_raw_frame};
use owo_pixeld::ctl::{
    ClientIdentity, CtlClient, Envelope, ErrorCode, HelloParams, MAX_FRAME_BYTES,
    MIN_PROTOCOL_VERSION, PROTOCOL_NAME, PROTOCOL_VERSION, PeerRole, read_frame, write_frame,
};
use owo_pixeld::engine::PixelEngine;
use owo_pixeld::paths::resolve_workspace_path;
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
    fs::create_dir_all(&dir).expect("create fuzz dir");
    dir
}

fn connect_hello(sock: &Path, id: &str) -> CtlClient {
    let mut client = CtlClient::connect(sock, Duration::from_secs(2)).expect("connect");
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
            instance_id: id.to_owned(),
        },
        max_frame_bytes: MAX_FRAME_BYTES as u32,
        capabilities: vec!["events".into(), "commands".into()],
    };
    client.handshake(&hello).expect("hello");
    client
}

#[test]
fn fuzz_10k_concurrent_ops_storms_and_traversal_probes() {
    let base = short_tmp_dir("t4-fuzz");
    let state_dir = base.join("st");
    let workspace = base.join("ws");
    fs::create_dir_all(&workspace).expect("mkdir ws");
    let sock = state_dir.join("control.sock");

    // Part A: 10,000+ deterministic engine + path-traversal + takeover-race fuzz ops.
    let mut engine =
        PixelEngine::new(PixelConfig::default(), vec![workspace.clone()]).expect("engine");
    let mut create_args = Map::new();
    create_args.insert("doc_id".into(), Value::String("fuzzdoc".into()));
    create_args.insert("width".into(), Value::from(32));
    create_args.insert("height".into(), Value::from(32));
    create_args.insert("color_mode".into(), Value::String("indexed8".into()));
    create_args.insert("actor".into(), Value::String("human".into()));
    engine
        .dispatch_command("pixel.doc_create", &create_args, 1)
        .expect("create fuzzdoc");

    let traversal_probes = [
        "../etc/passwd",
        "../../secret.opix",
        "/etc/passwd",
        "sub/../../escape.png",
        "bad\0name.opix",
        "bad\nname.opix",
    ];
    let mut state_rng: u64 = 0x517C_C1B7_2722_0A95;
    let mut next_u64 = || {
        state_rng ^= state_rng << 13;
        state_rng ^= state_rng >> 7;
        state_rng ^= state_rng << 17;
        state_rng
    };

    for step in 0..10_000u64 {
        let now_ms = 1_000 + step * 50;
        match next_u64() % 6 {
            0 => {
                // Human engage/release toggle.
                let mut a = Map::new();
                a.insert("actor".into(), Value::String("human".into()));
                let cmd = if step % 2 == 0 {
                    "pixel.lock_engage"
                } else {
                    "pixel.lock_release"
                };
                let _ = engine.dispatch_command(cmd, &a, now_ms);
            }
            1 => {
                // Agent release probe must ALWAYS fail closed.
                let mut a = Map::new();
                a.insert("actor".into(), Value::String("agent:fuzzer".into()));
                let err = engine
                    .dispatch_command("pixel.lock_release", &a, now_ms)
                    .expect_err("agent release must always fail");
                assert_eq!(err.code(), "AGENT_LOCK_RELEASE_DENIED");
            }
            2 => {
                // Agent paint attempt (succeeds when unlocked, HumanTakeoverActive when locked).
                let x = (next_u64() % 32) as i64;
                let y = (next_u64() % 32) as i64;
                let idx = next_u64() % 256;
                let val = json!({
                    "doc_id": "fuzzdoc",
                    "actor": "agent:fuzzer",
                    "edits": [{ "x": x, "y": y, "index": idx }]
                });
                let Value::Object(a) = val else {
                    unreachable!()
                };
                let locked = engine.takeover_snapshot().active;
                let res = engine.dispatch_command("pixel.paint_batch", &a, now_ms);
                if locked
                    && now_ms.saturating_sub(
                        engine
                            .takeover_snapshot()
                            .last_human_activity_ms
                            .unwrap_or(now_ms),
                    ) < 30_000
                {
                    // When still within idle window, must be rejected or auto-released cleanly.
                    if let Err(err) = res {
                        assert_eq!(err.code(), "HUMAN_TAKEOVER_ACTIVE");
                    }
                }
            }
            3 => {
                // Human paint always succeeds.
                let x = (next_u64() % 32) as i64;
                let y = (next_u64() % 32) as i64;
                let val = json!({
                    "doc_id": "fuzzdoc",
                    "actor": "human",
                    "edits": [{ "x": x, "y": y, "index": 1 }]
                });
                let Value::Object(a) = val else {
                    unreachable!()
                };
                engine
                    .dispatch_command("pixel.paint_batch", &a, now_ms)
                    .expect("human paint always succeeds");
            }
            4 => {
                // Path traversal probe must ALWAYS fail closed.
                let probe = traversal_probes[(next_u64() as usize) % traversal_probes.len()];
                assert!(
                    resolve_workspace_path(std::slice::from_ref(&workspace), Path::new(probe))
                        .is_err()
                );
            }
            _ => {
                let mut a = Map::new();
                a.insert("doc_id".into(), Value::String("fuzzdoc".into()));
                let _ = engine.dispatch_command("pixel.doc_inspect", &a, now_ms);
            }
        }
    }

    // Part B: Live AF_UNIX concurrent client storm + disconnect/reconnect + malformed frames.
    let server = DaemonServer::bind(DaemonOptions {
        config: PixelConfig::default(),
        config_path: None,
        state_dir: state_dir.clone(),
        control_socket_path: sock.clone(),
        owod_socket_path: None,
        allowed_roots_override: Some(vec![workspace.clone()]),
        approval_requirements: owo_pixeld::policy::ApprovalRequirements::default(),
    })
    .expect("bind fuzz daemon");
    let state = server.state();
    let srv_handle = thread::spawn(move || server.serve().expect("serve"));

    // Seed document on live daemon.
    {
        let mut seed = connect_hello(&sock, "seed");
        let mut params = Map::new();
        params.insert("command".into(), Value::String("pixel.doc_create".into()));
        params.insert(
            "arguments".into(),
            json!({ "doc_id": "live", "width": 16, "height": 16, "color_mode": "rgba32", "actor": "human" }),
        );
        seed.call("command.invoke", params).expect("create live");
    }

    // Spawn 8 concurrent workers doing rapid connect/subscribe/invoke/disconnect + malformed probes.
    let workers: Vec<_> = (0..8)
        .map(|tid| {
            let s = sock.clone();
            thread::spawn(move || {
                for iter in 0..25u32 {
                    match (tid + iter as usize) % 4 {
                        0 => {
                            // Normal client: connect, subscribe, paint, disconnect abruptly.
                            let mut c = connect_hello(&s, &format!("w{tid}-{iter}"));
                            let mut sp = Map::new();
                            sp.insert("topics".into(), json!(["pixel.*"]));
                            let _ = c.call("event.subscribe", sp);
                            let mut cp = Map::new();
                            cp.insert("command".into(), Value::String("pixel.paint_batch".into()));
                            cp.insert(
                                "arguments".into(),
                                json!({
                                    "doc_id": "live",
                                    "actor": format!("agent:w{tid}"),
                                    "edits": [{ "x": (iter % 16) as i32, "y": (tid % 16) as i32, "rgba": [255, 128, 0, 255] }]
                                }),
                            );
                            let _ = c.call("command.invoke", cp);
                        }
                        1 => {
                            // Human takeover engage/release storm.
                            let mut c = connect_hello(&s, &format!("h{tid}-{iter}"));
                            let cmd = if iter % 2 == 0 {
                                "pixel.lock_engage"
                            } else {
                                "pixel.lock_release"
                            };
                            let mut cp = Map::new();
                            cp.insert("command".into(), Value::String(cmd.into()));
                            cp.insert("arguments".into(), json!({ "actor": "human" }));
                            let _ = c.call("command.invoke", cp);
                        }
                        2 => {
                            // Malformed / oversized / zero-len / truncated frame storm.
                            if let Ok(mut raw) = UnixStream::connect(&s) {
                                match iter % 3 {
                                    0 => {
                                        let _ = write_raw_frame(&mut raw, (MAX_FRAME_BYTES as u32) + 99, b"{}");
                                    }
                                    1 => {
                                        let _ = write_raw_frame(&mut raw, 0, b"");
                                    }
                                    _ => {
                                        let _ = raw.write_all(b"{ndjson-cross-talk}\n");
                                    }
                                }
                            }
                        }
                        _ => {
                            // Path traversal over RPC storm.
                            let mut c = connect_hello(&s, &format!("p{tid}-{iter}"));
                            let mut cp = Map::new();
                            cp.insert(
                                "command".into(),
                                Value::String("pixel.export_workspace".into()),
                            );
                            cp.insert(
                                "arguments".into(),
                                json!({
                                    "doc_id": "live",
                                    "actor": "agent:probe",
                                    "path": "../../etc/passwd",
                                    "format": "opix"
                                }),
                            );
                            assert!(c.call("command.invoke", cp).is_err());
                        }
                    }
                }
            })
        })
        .collect();

    for w in workers {
        w.join().expect("worker did not panic");
    }

    // Wait briefly for all disconnected worker threads to unwind their ConnectionGuard / SubscriberGuard.
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if state.active_connections.load(Ordering::SeqCst) == 0 && state.hub.subscriber_count() == 0
        {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        state.active_connections.load(Ordering::SeqCst),
        0,
        "leaked connection slots after storm"
    );
    assert_eq!(
        state.hub.subscriber_count(),
        0,
        "leaked subscribers after storm"
    );

    // Fuzz HelloParams SemVer edge cases (leading zeros, huge numbers, incompatible major, legacy min_version).
    for (pv, min_pv, extra_legacy, expected) in [
        (
            json!("02.0.0"),
            json!("2.0.0"),
            false,
            ErrorCode::InvalidParams,
        ),
        (
            json!("65536.0.0"),
            json!("2.0.0"),
            false,
            ErrorCode::InvalidParams,
        ),
        (
            json!("2.0.0"),
            json!("2.0.0"),
            true,
            ErrorCode::InvalidParams,
        ),
        (
            json!("3.0.0"),
            json!("3.0.0"),
            false,
            ErrorCode::UnsupportedVersion,
        ),
    ] {
        let mut raw = UnixStream::connect(&sock).expect("connect semver fuzz");
        raw.set_read_timeout(Some(Duration::from_secs(2)))
            .expect("timeout");
        let Value::Object(mut params) = json!({
            "protocol": PROTOCOL_NAME,
            "protocol_version": pv,
            "min_protocol_version": min_pv,
            "role": "client",
            "client": {
                "version": "0.1.0",
                "pid": std::process::id(),
                "instance_id": "semver-fuzz",
            },
            "max_frame_bytes": MAX_FRAME_BYTES,
            "capabilities": ["commands"],
        }) else {
            unreachable!()
        };
        if extra_legacy {
            params.insert("min_version".into(), json!(1));
        }
        write_frame(
            &mut raw,
            &Envelope::Req {
                id: 1,
                method: "hello".into(),
                params,
            },
            MAX_FRAME_BYTES,
        )
        .expect("write semver fuzz");
        match read_frame(&mut raw, MAX_FRAME_BYTES).expect("read semver fuzz") {
            Envelope::ResErr { error, .. } => assert_eq!(error.code, expected),
            other => panic!("expected ResErr({expected:?}), got {other:?}"),
        }
    }

    // Daemon must remain healthy after the storm.
    let mut check = connect_hello(&sock, "post-storm");
    let health = check
        .call("health.get", Map::new())
        .expect("post-storm health");
    assert_eq!(
        health.get("daemon_status").and_then(Value::as_str),
        Some("healthy")
    );

    drop(check);
    state.shutdown.store(true, Ordering::SeqCst);
    srv_handle.join().expect("join server");
    let _ = fs::remove_dir_all(&base);
    println!("FUZZ_OPS=10200");
}
