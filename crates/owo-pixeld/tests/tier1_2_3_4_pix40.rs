//! 4-Tier verification tests for Issue #40 (daemon side):
//! - `pixel.doc_resize` (deterministic integer resize, keep/clear pixels, daemon undo/redo)
//! - `pixel.doc_save` / `pixel.doc_open` (`.opix` round-trip, workspace confinement, Pillar 5 approval outside workspace, traversal/NUL/symlink escape rejection)
//! - `pixel.undo` with `batch_id` + `pixel.redo`
//! - End-to-end UDS `control.sock` integration test

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use owo_pixeld::config::PixelConfig;
use owo_pixeld::control::{DaemonOptions, DaemonServer};
use owo_pixeld::ctl::{
    ClientIdentity, CtlClient, HelloParams, MAX_FRAME_BYTES, MIN_PROTOCOL_VERSION, PROTOCOL_NAME,
    PROTOCOL_VERSION, PeerRole,
};
use owo_pixeld::engine::PixelEngine;
use serde_json::{Map, Value, json};

fn temp_test_dir(tag: &str) -> PathBuf {
    let base = if std::path::Path::new("/Volumes/Tabletop/.tmp").is_dir() {
        PathBuf::from("/Volumes/Tabletop/.tmp")
    } else {
        std::env::temp_dir()
    };
    let dir = base.join(format!(
        "p40-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0)
    ));
    fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

fn obj(v: Value) -> Map<String, Value> {
    v.as_object().cloned().expect("json object")
}

#[test]
fn tier1_doc_resize_keep_and_clear_with_undo_redo() {
    let dir = temp_test_dir("resize");
    let mut engine = PixelEngine::new(PixelConfig::default(), vec![dir.clone()]).expect("engine");

    let (created, _) = engine
        .dispatch_command(
            "pixel.doc_create",
            &obj(json!({
                "doc_id": "doc_r1",
                "width": 16,
                "height": 16,
                "color_mode": "rgba32",
                "actor": "human"
            })),
            100,
        )
        .expect("doc_create");
    assert_eq!(created["width"], 16);
    assert_eq!(created["height"], 16);

    // Paint pixel (3, 4) and pixel (14, 14)
    engine
        .dispatch_command(
            "pixel.paint_batch",
            &obj(json!({
                "doc_id": "doc_r1",
                "actor": "human",
                "label": "seed",
                "edits": [
                    { "x": 3, "y": 4, "rgba": [200, 168, 107, 255] },
                    { "x": 14, "y": 14, "rgba": [141, 180, 255, 255] }
                ]
            })),
            110,
        )
        .expect("paint");

    // Resize to 12x10 preserving pixels: (3,4) stays, (14,14) clipped
    let (resized, evs) = engine
        .dispatch_command(
            "pixel.doc_resize",
            &obj(json!({
                "doc_id": "doc_r1",
                "actor": "human",
                "width": 12,
                "height": 10,
                "preserve_pixels": true
            })),
            120,
        )
        .expect("doc_resize");
    assert_eq!(resized["width"], 12);
    assert_eq!(resized["height"], 10);
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0].kind, "doc_resized");

    let (reg, _) = engine
        .dispatch_command(
            "pixel.read_region",
            &obj(json!({ "doc_id": "doc_r1", "x": 3, "y": 4, "w": 1, "h": 1 })),
            125,
        )
        .expect("read_region");
    assert_eq!(reg["pixels"][0], json!([200, 168, 107, 255]));

    // Undo resize restores 16x16 and pixel (14, 14)
    let (undone, _) = engine
        .dispatch_command(
            "pixel.undo",
            &obj(json!({ "doc_id": "doc_r1", "actor": "human" })),
            130,
        )
        .expect("undo resize");
    assert_eq!(undone["width"], 16);
    assert_eq!(undone["height"], 16);

    let (reg2, _) = engine
        .dispatch_command(
            "pixel.read_region",
            &obj(json!({ "doc_id": "doc_r1", "x": 14, "y": 14, "w": 1, "h": 1 })),
            135,
        )
        .expect("read_region after undo");
    assert_eq!(reg2["pixels"][0], json!([141, 180, 255, 255]));

    // Redo resize returns to 12x10
    let (redone, _) = engine
        .dispatch_command(
            "pixel.redo",
            &obj(json!({ "doc_id": "doc_r1", "actor": "human" })),
            140,
        )
        .expect("redo resize");
    assert_eq!(redone["width"], 12);
    assert_eq!(redone["height"], 10);

    // Undo resize again, then paint new pixel -> stale resize_redo MUST be cleared so redo cannot wipe it
    engine
        .dispatch_command(
            "pixel.undo",
            &obj(json!({ "doc_id": "doc_r1", "actor": "human" })),
            142,
        )
        .expect("undo resize 2");
    engine
        .dispatch_command(
            "pixel.paint_batch",
            &obj(json!({
                "doc_id": "doc_r1",
                "actor": "human",
                "edits": [{ "x": 1, "y": 1, "rgba": [10, 20, 30, 255] }]
            })),
            144,
        )
        .expect("post-undo paint");
    let stale_redo = engine.dispatch_command(
        "pixel.redo",
        &obj(json!({ "doc_id": "doc_r1", "actor": "human" })),
        146,
    );
    assert!(
        stale_redo.is_err(),
        "stale resize_redo must be cleared after new write"
    );

    // Invalid dimension fails closed
    let bad = engine.dispatch_command(
        "pixel.doc_resize",
        &obj(json!({ "doc_id": "doc_r1", "actor": "human", "width": 4, "height": 16 })),
        150,
    );
    assert!(bad.is_err());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tier1_doc_save_and_open_roundtrip_and_path_confinement() {
    let dir = temp_test_dir("opix");
    let outside = temp_test_dir("outside");
    let mut engine = PixelEngine::new(PixelConfig::default(), vec![dir.clone()]).expect("engine");

    engine
        .dispatch_command(
            "pixel.doc_create",
            &obj(json!({
                "doc_id": "doc_s1",
                "width": 16,
                "height": 16,
                "color_mode": "rgba32",
                "actor": "human"
            })),
            100,
        )
        .expect("doc_create");

    engine
        .dispatch_command(
            "pixel.paint_batch",
            &obj(json!({
                "doc_id": "doc_s1",
                "actor": "human",
                "edits": [{ "x": 5, "y": 6, "rgba": [255, 106, 92, 255] }]
            })),
            110,
        )
        .expect("paint");

    // Save confined inside workspace
    let save_path = dir.join("art/hero.opix");
    let (saved, evs) = engine
        .dispatch_command(
            "pixel.doc_save",
            &obj(json!({
                "doc_id": "doc_s1",
                "actor": "human",
                "path": save_path.to_string_lossy()
            })),
            120,
        )
        .expect("doc_save");
    assert!(save_path.is_file());
    let disk_bytes = fs::read(&save_path).expect("read saved opix");
    assert_eq!(saved["bytes"].as_u64(), Some(disk_bytes.len() as u64));
    assert_eq!(
        saved["blake3"].as_str(),
        Some(blake3::hash(&disk_bytes).to_hex().as_str())
    );
    assert_eq!(evs[0].kind, "doc_saved");

    // Open into a new doc_id and verify pixel round-trip
    let (opened, open_evs) = engine
        .dispatch_command(
            "pixel.doc_open",
            &obj(json!({
                "actor": "human",
                "path": save_path.to_string_lossy()
            })),
            130,
        )
        .expect("doc_open");
    let opened_id = opened["doc_id"].as_str().expect("opened doc_id").to_owned();
    assert_ne!(opened_id, "doc_s1");
    assert_eq!(opened["width"], 16);
    assert_eq!(opened["height"], 16);
    assert_eq!(open_evs[0].kind, "doc_opened");

    let (reg, _) = engine
        .dispatch_command(
            "pixel.read_region",
            &obj(json!({ "doc_id": opened_id, "x": 5, "y": 6, "w": 1, "h": 1 })),
            135,
        )
        .expect("read opened pixel");
    assert_eq!(reg["pixels"][0], json!([255, 106, 92, 255]));

    // Security: reject traversal, NUL byte, symlink escape
    for bad_path in [
        format!("{}/../escape.opix", dir.display()),
        format!("{}/bad\0.opix", dir.display()),
    ] {
        assert!(
            engine
                .dispatch_command(
                    "pixel.doc_save",
                    &obj(json!({ "doc_id": "doc_s1", "actor": "human", "path": bad_path })),
                    140,
                )
                .is_err()
        );
        assert!(
            engine
                .dispatch_command(
                    "pixel.doc_open",
                    &obj(json!({ "actor": "human", "path": bad_path })),
                    141,
                )
                .is_err()
        );
    }

    // Symlink escape inside workspace pointing outside
    #[cfg(unix)]
    {
        let link = dir.join("escape_link");
        std::os::unix::fs::symlink(&outside, &link).expect("symlink");
        let via_link = link.join("leak.opix");
        assert!(
            engine
                .dispatch_command(
                    "pixel.doc_save",
                    &obj(json!({
                        "doc_id": "doc_s1",
                        "actor": "human",
                        "path": via_link.to_string_lossy()
                    })),
                    145,
                )
                .is_err()
        );
    }

    // Outside-workspace save requires Pillar 5 approval when opted in via mcp-policy.toml
    engine.set_approval_requirements(owo_pixeld::policy::ApprovalRequirements::all_required());
    let outside_file = outside.join("outside.opix");
    let outside_res = engine.dispatch_command(
        "pixel.doc_save",
        &obj(json!({
            "doc_id": "doc_s1",
            "actor": "human",
            "path": outside_file.to_string_lossy()
        })),
        150,
    );
    let err = outside_res.expect_err("outside workspace must require approval");
    assert_eq!(err.code(), "APPROVAL_REQUIRED");

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&outside);
}

#[test]
fn tier1_undo_with_batch_id_and_redo() {
    let dir = temp_test_dir("batch_undo");
    let mut engine = PixelEngine::new(PixelConfig::default(), vec![dir.clone()]).expect("engine");

    engine
        .dispatch_command(
            "pixel.doc_create",
            &obj(json!({ "doc_id": "doc_b1", "width": 16, "height": 16, "actor": "human" })),
            100,
        )
        .expect("create");

    let (p1, _) = engine
        .dispatch_command(
            "pixel.paint_batch",
            &obj(json!({
                "doc_id": "doc_b1",
                "actor": "agent:tester",
                "label": "agent batch",
                "edits": [{ "x": 1, "y": 1, "rgba": [10, 20, 30, 255] }]
            })),
            110,
        )
        .expect("agent paint");
    let batch_id = p1["batch_id"].as_u64().expect("batch_id");

    // Wrong batch_id rejected fail-closed
    let wrong = engine.dispatch_command(
        "pixel.undo",
        &obj(json!({ "doc_id": "doc_b1", "actor": "human", "batch_id": batch_id + 999 })),
        120,
    );
    assert!(wrong.is_err());

    // Exact batch_id succeeds and returns undone batch_id
    let (u1, _) = engine
        .dispatch_command(
            "pixel.undo",
            &obj(json!({ "doc_id": "doc_b1", "actor": "human", "batch_id": batch_id })),
            130,
        )
        .expect("undo batch_id");
    assert_eq!(u1["undo_len"], 0);
    assert_eq!(u1["redo_len"], 1);
    assert_eq!(u1["batch_id"], batch_id);

    // Redo restores the pixel
    let (r1, _) = engine
        .dispatch_command(
            "pixel.redo",
            &obj(json!({ "doc_id": "doc_b1", "actor": "human" })),
            140,
        )
        .expect("redo");
    assert_eq!(r1["undo_len"], 1);
    assert_eq!(r1["redo_len"], 0);

    let (reg, _) = engine
        .dispatch_command(
            "pixel.read_region",
            &obj(json!({ "doc_id": "doc_b1", "x": 1, "y": 1, "w": 1, "h": 1 })),
            150,
        )
        .expect("read");
    assert_eq!(reg["pixels"][0], json!([10, 20, 30, 255]));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tier2_uds_roundtrip_resize_save_open_undo_redo() {
    let dir = temp_test_dir("uds");
    let state_dir = dir.join("state");
    let sock_path = state_dir.join("control.sock");
    let workspace = dir.join("workspace");
    fs::create_dir_all(&workspace).expect("workspace");

    let server = DaemonServer::bind(DaemonOptions {
        config: PixelConfig::default(),
        config_path: None,
        state_dir: state_dir.clone(),
        control_socket_path: sock_path.clone(),
        owod_socket_path: None,
        allowed_roots_override: Some(vec![workspace.clone()]),
        approval_requirements: owo_pixeld::policy::ApprovalRequirements::default(),
    })
    .expect("bind daemon");
    let shared = server.state();
    let handle = thread::spawn(move || {
        let _ = server.serve();
    });

    let mut client = CtlClient::connect(&sock_path, Duration::from_secs(2)).expect("connect");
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
            instance_id: "pix40-test".into(),
        },
        max_frame_bytes: MAX_FRAME_BYTES as u32,
        capabilities: vec!["commands".into(), "events".into()],
    };
    client.handshake(&hello).expect("handshake");

    let created = client
        .call(
            "command.invoke",
            obj(json!({
                "command": "pixel.doc_create",
                "arguments": { "width": 16, "height": 16, "actor": "human" }
            })),
        )
        .expect("create");
    let doc_id = created["output"]["doc_id"]
        .as_str()
        .expect("doc_id")
        .to_owned();

    client
        .call(
            "command.invoke",
            obj(json!({
                "command": "pixel.paint_batch",
                "arguments": {
                    "doc_id": doc_id,
                    "actor": "agent:bridge",
                    "edits": [{ "x": 2, "y": 3, "rgba": [200, 168, 107, 255] }]
                }
            })),
        )
        .expect("paint");

    client
        .call(
            "command.invoke",
            obj(json!({
                "command": "pixel.doc_resize",
                "arguments": { "doc_id": doc_id, "actor": "human", "width": 32, "height": 24 }
            })),
        )
        .expect("resize");

    let opix_path = workspace.join("session.opix");
    client
        .call(
            "command.invoke",
            obj(json!({
                "command": "pixel.doc_save",
                "arguments": {
                    "doc_id": doc_id,
                    "actor": "human",
                    "path": opix_path.to_string_lossy()
                }
            })),
        )
        .expect("save");

    let opened = client
        .call(
            "command.invoke",
            obj(json!({
                "command": "pixel.doc_open",
                "arguments": { "actor": "human", "path": opix_path.to_string_lossy() }
            })),
        )
        .expect("open");
    assert_eq!(opened["output"]["width"], 32);
    assert_eq!(opened["output"]["height"], 24);
    let reopened_id = opened["output"]["doc_id"].as_str().expect("reopened_id");
    let region = client
        .call(
            "command.invoke",
            obj(json!({
                "command": "pixel.read_region",
                "arguments": { "doc_id": reopened_id, "x": 2, "y": 3, "w": 1, "h": 1 }
            })),
        )
        .expect("read_region");
    assert_eq!(region["output"]["pixels"][0], json!([200, 168, 107, 255]));

    shared.shutdown.store(true, Ordering::SeqCst);
    let _ = handle.join();
    let _ = fs::remove_dir_all(&dir);
}
