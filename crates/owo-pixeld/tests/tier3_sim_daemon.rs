//! Tier 3 (Sim, 2-10 s) verification for PIX-10 (`owo-pixeld`).
//! Deterministic daemon state replay from recorded `owo-ctl/v1` session transcripts
//! (interleaved agent batches, Instant Human Takeover Lock, rejected agent writes &
//! lock-release attempts, idle auto-release, toroidal noise, undo/redo) producing
//! a bit-identical BLAKE3 digest on every run.

use owo_pixeld::config::PixelConfig;
use owo_pixeld::engine::{PixelEngine, TranscriptStep};
use serde_json::{Map, Value, json};

fn obj(val: Value) -> Map<String, Value> {
    match val {
        Value::Object(m) => m,
        _ => panic!("expected JSON object"),
    }
}

fn step(now_ms: u64, command: &str, args: Value, expect_err: Option<&str>) -> TranscriptStep {
    TranscriptStep {
        now_ms,
        command: command.to_owned(),
        arguments: obj(args),
        expect_error_code: expect_err.map(str::to_owned),
    }
}

fn canonical_transcript() -> Vec<TranscriptStep> {
    vec![
        step(
            1_000,
            "pixel.doc_create",
            json!({ "doc_id": "sim_tile", "width": 64, "height": 64, "color_mode": "indexed4", "actor": "agent:sim1" }),
            None,
        ),
        step(
            1_100,
            "pixel.noise_generate",
            json!({ "doc_id": "sim_tile", "actor": "agent:sim1", "preset": "rock", "seed": 42 }),
            None,
        ),
        step(
            1_200,
            "pixel.paint_batch",
            json!({
                "doc_id": "sim_tile",
                "actor": "agent:sim1",
                "label": "highlight",
                "edits": [
                    { "x": 10, "y": 10, "index": 15 },
                    { "x": 11, "y": 10, "index": 14 },
                    { "x": 10, "y": 11, "index": 14 }
                ]
            }),
            None,
        ),
        // Human engages Instant Human Takeover Lock on pointer down.
        step(
            2_000,
            "pixel.lock_engage",
            json!({ "actor": "human", "reason": "pointer_down" }),
            None,
        ),
        // Agent write rejected fail-closed.
        step(
            2_100,
            "pixel.paint_batch",
            json!({
                "doc_id": "sim_tile",
                "actor": "agent:sim1",
                "edits": [{ "x": 0, "y": 0, "index": 1 }]
            }),
            Some("HUMAN_TAKEOVER_ACTIVE"),
        ),
        // Agent undo rejected fail-closed.
        step(
            2_150,
            "pixel.undo",
            json!({ "doc_id": "sim_tile", "actor": "agent:sim1" }),
            Some("HUMAN_TAKEOVER_ACTIVE"),
        ),
        // Agent attempt to release lock unconditionally denied.
        step(
            2_200,
            "pixel.lock_release",
            json!({ "actor": "agent:sim1" }),
            Some("AGENT_LOCK_RELEASE_DENIED"),
        ),
        // Human edit succeeds and refreshes idle timer to 5_000 ms.
        step(
            5_000,
            "pixel.paint_batch",
            json!({
                "doc_id": "sim_tile",
                "actor": "human",
                "label": "human_touchup",
                "edits": [{ "x": 32, "y": 32, "index": 12 }]
            }),
            None,
        ),
        // Human adds a second layer and frame.
        step(
            5_500,
            "pixel.layer_mutate",
            json!({ "doc_id": "sim_tile", "actor": "human", "op": "add", "name": "Details" }),
            None,
        ),
        step(
            5_600,
            "pixel.frame_mutate",
            json!({ "doc_id": "sim_tile", "actor": "human", "op": "add", "duration_ms": 120 }),
            None,
        ),
        // Still locked at +29.999 s after last human write (5_600 + 29_999 = 35_599).
        step(
            35_599,
            "pixel.paint_batch",
            json!({
                "doc_id": "sim_tile",
                "actor": "agent:sim1",
                "edits": [{ "x": 1, "y": 1, "index": 2 }]
            }),
            Some("HUMAN_TAKEOVER_ACTIVE"),
        ),
        // Idle timeout (30 s) auto-releases at 35_600 ms -> agent resumes cleanly.
        step(
            35_600,
            "pixel.paint_batch",
            json!({
                "doc_id": "sim_tile",
                "actor": "agent:sim1",
                "label": "resumed_pass",
                "edits": [{ "x": 20, "y": 20, "index": 7 }]
            }),
            None,
        ),
        // Single-step Cmd+Z batch undo + redo round-trip.
        step(
            35_700,
            "pixel.undo",
            json!({ "doc_id": "sim_tile", "actor": "human" }),
            None,
        ),
        step(
            35_800,
            "pixel.redo",
            json!({ "doc_id": "sim_tile", "actor": "human" }),
            None,
        ),
        // Read-only inspections work at any time.
        step(
            35_900,
            "pixel.doc_inspect",
            json!({ "doc_id": "sim_tile" }),
            None,
        ),
        step(
            35_950,
            "pixel.history_list",
            json!({ "doc_id": "sim_tile" }),
            None,
        ),
    ]
}

#[test]
fn deterministic_daemon_transcript_replay_is_bit_identical() {
    let transcript = canonical_transcript();

    let mut eng_a = PixelEngine::new(PixelConfig::default(), Vec::new()).expect("engine A");
    let mut eng_b = PixelEngine::new(PixelConfig::default(), Vec::new()).expect("engine B");

    let sum_a = eng_a.replay_transcript(&transcript).expect("replay A");
    let sum_b = eng_b.replay_transcript(&transcript).expect("replay B");

    assert_eq!(sum_a, sum_b);
    assert_eq!(sum_a.steps_executed, transcript.len());
    assert_eq!(sum_a.expected_rejections, 4);
    assert_eq!(sum_a.state_blake3.len(), 64);

    // Serialize + deserialize transcript JSON to prove wire-level replay parity.
    let wire_json = serde_json::to_string(&transcript).expect("serialize transcript");
    let parsed: Vec<TranscriptStep> =
        serde_json::from_str(&wire_json).expect("deserialize transcript");
    let mut eng_c = PixelEngine::new(PixelConfig::default(), Vec::new()).expect("engine C");
    let sum_c = eng_c.replay_transcript(&parsed).expect("replay C");
    assert_eq!(sum_a.state_blake3, sum_c.state_blake3);

    println!("DAEMON_REPLAY_BLAKE3={}", sum_a.state_blake3);
}
