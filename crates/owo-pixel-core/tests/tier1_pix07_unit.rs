use owo_pixel_core::{
    AnimationTag, CanvasSize, ColorMode, CoreError, Document, Frame, FrameId, PlaybackState,
    TagDirection, TimelinePlayer,
};

fn doc_with_durations(durations: &[u32]) -> Document {
    assert!(!durations.is_empty());
    let mut doc =
        Document::new(CanvasSize::new(16, 16).expect("16x16"), ColorMode::Rgba32).expect("new doc");
    doc.set_frame_duration(0, durations[0]).expect("dur 0");
    for &dur in &durations[1..] {
        doc.add_frame(dur).expect("add frame");
    }
    doc
}

#[test]
fn forward_tag_exact_ms_stepping_and_looping() {
    let mut doc = doc_with_durations(&[100, 50, 150, 200, 100]);
    doc.add_tag("walk", 1, 3, TagDirection::Forward)
        .expect("add walk");

    let mut player = TimelinePlayer::new();
    player.set_tag(&doc, Some("walk")).expect("set walk");
    assert_eq!(player.frame_index(), 1);
    assert_eq!(player.active_sequence(&doc), vec![1, 2, 3]);

    // Stopped player does not advance time.
    let stopped_tick = player.advance_ms(&doc, 500);
    assert_eq!(stopped_tick.frame_index, 1);
    assert!(!stopped_tick.frame_changed);
    assert_eq!(stopped_tick.loops_completed, 0);
    assert_eq!(stopped_tick.state, PlaybackState::Stopped);

    player.play();

    // 49 ms: still on frame 1 (duration 50 ms).
    let t1 = player.advance_ms(&doc, 49);
    assert_eq!(t1.frame_index, 1);
    assert!(!t1.frame_changed);
    assert_eq!(player.accumulated_ms(), 49);

    // +1 ms (total 50 ms): exact boundary into frame 2.
    let t2 = player.advance_ms(&doc, 1);
    assert_eq!(t2.frame_index, 2);
    assert!(t2.frame_changed);
    assert_eq!(player.accumulated_ms(), 0);

    // +149 ms: still on frame 2 (duration 150 ms).
    let t3 = player.advance_ms(&doc, 149);
    assert_eq!(t3.frame_index, 2);
    assert!(!t3.frame_changed);

    // +201 ms: finishes frame 2 (1 ms left) + finishes frame 3 (200 ms) -> wraps to frame 1.
    let t4 = player.advance_ms(&doc, 201);
    assert_eq!(t4.frame_index, 1);
    assert!(t4.frame_changed);
    assert_eq!(t4.loops_completed, 1);
    assert_eq!(player.completed_loops(), 1);
    assert_eq!(player.accumulated_ms(), 0);
}

#[test]
fn reverse_tag_exact_ms_stepping_and_non_looping() {
    let mut doc = doc_with_durations(&[80, 120, 60, 40]);
    doc.add_tag("recoil", 1, 3, TagDirection::Reverse)
        .expect("add recoil");

    let mut player = TimelinePlayer::new();
    player.set_tag(&doc, Some("recoil")).expect("set recoil");
    assert_eq!(player.active_sequence(&doc), vec![3, 2, 1]);
    assert_eq!(player.frame_index(), 3);

    player.set_looping(false);
    player.play();

    // Frame 3 (40ms) -> Frame 2 (60ms) -> Frame 1 (120ms) -> Stops at Frame 1.
    let t1 = player.advance_ms(&doc, 40);
    assert_eq!(t1.frame_index, 2);
    assert_eq!(t1.state, PlaybackState::Playing);

    let t2 = player.advance_ms(&doc, 60);
    assert_eq!(t2.frame_index, 1);
    assert_eq!(t2.state, PlaybackState::Playing);

    let t3 = player.advance_ms(&doc, 150);
    assert_eq!(t3.frame_index, 1);
    assert_eq!(t3.loops_completed, 1);
    assert_eq!(t3.state, PlaybackState::Stopped);
    assert_eq!(player.accumulated_ms(), 0);
}

#[test]
fn pingpong_tag_boundaries_single_two_and_multi_frame() {
    let mut doc = doc_with_durations(&[100, 100, 100, 100]);
    doc.add_tag("pp4", 0, 3, TagDirection::PingPong)
        .expect("pp4");
    doc.add_tag("pp2", 1, 2, TagDirection::PingPong)
        .expect("pp2");
    doc.add_tag("pp1", 2, 2, TagDirection::PingPong)
        .expect("pp1");

    // 4-frame PingPong: [0, 1, 2, 3, 2, 1] -> loops back to 0.
    let mut player = TimelinePlayer::new();
    player.set_tag(&doc, Some("pp4")).expect("set pp4");
    assert_eq!(player.active_sequence(&doc), vec![0, 1, 2, 3, 2, 1]);
    player.play();

    let mut visited = vec![player.frame_index()];
    for _ in 0..7 {
        let tick = player.advance_ms(&doc, 100);
        visited.push(tick.frame_index);
    }
    assert_eq!(visited, vec![0, 1, 2, 3, 2, 1, 0, 1]);
    assert_eq!(player.completed_loops(), 1);

    // 2-frame PingPong: [1, 2] -> loops back to 1 without double-bounce.
    player.set_tag(&doc, Some("pp2")).expect("set pp2");
    assert_eq!(player.active_sequence(&doc), vec![1, 2]);
    let mut visited2 = vec![player.frame_index()];
    for _ in 0..3 {
        visited2.push(player.advance_ms(&doc, 100).frame_index);
    }
    assert_eq!(visited2, vec![1, 2, 1, 2]);

    // 1-frame PingPong: [2] stays on 2 and counts loops.
    player.set_tag(&doc, Some("pp1")).expect("set pp1");
    assert_eq!(player.active_sequence(&doc), vec![2]);
    let t = player.advance_ms(&doc, 350);
    assert_eq!(t.frame_index, 2);
    assert_eq!(t.loops_completed, 3);
    assert_eq!(player.accumulated_ms(), 50);
}

#[test]
fn huge_delta_ms_completes_in_o1_without_overflow() {
    let doc = doc_with_durations(&[10, 20, 30]); // cycle = 60 ms
    let mut player = TimelinePlayer::new();
    player.play();

    let tick = player.advance_ms(&doc, u64::MAX);
    // u64::MAX = 18_446_744_073_709_551_615
    // u64::MAX / 60 = 307_445_734_561_825_860, remainder = 15 ms -> frame 1 (10ms consumed, 5ms into frame 1)
    assert_eq!(tick.loops_completed, u64::MAX / 60);
    assert_eq!(tick.frame_index, 1);
    assert_eq!(player.accumulated_ms(), 5);
}

#[test]
fn step_next_step_prev_seek_and_pause_stop() {
    let mut doc = doc_with_durations(&[100, 100, 100, 100]);
    doc.add_tag("idle", 1, 3, TagDirection::Forward)
        .expect("idle");

    let mut player = TimelinePlayer::new();
    player.set_tag(&doc, Some("idle")).expect("set idle");
    assert_eq!(player.frame_index(), 1);

    assert_eq!(player.step_next(&doc).frame_index, 2);
    assert_eq!(player.step_next(&doc).frame_index, 3);
    assert_eq!(player.step_next(&doc).frame_index, 1); // wraps
    assert_eq!(player.step_prev(&doc).frame_index, 3); // wraps backward

    // Seek inside tag preserves tag.
    let s1 = player.seek_frame(&doc, 2).expect("seek 2");
    assert_eq!(s1.frame_index, 2);
    assert_eq!(player.active_tag(), Some("idle"));

    // Seek outside tag falls back to full timeline cleanly.
    let s2 = player.seek_frame(&doc, 0).expect("seek 0");
    assert_eq!(s2.frame_index, 0);
    assert_eq!(player.active_tag(), None);

    // Out-of-bounds seek returns InvalidIndex.
    assert_eq!(
        player.seek_frame(&doc, 99),
        Err(CoreError::InvalidIndex { index: 99, len: 4 })
    );

    // Pause freezes clock; stop resets to start of sequence.
    player.play();
    player.advance_ms(&doc, 150);
    assert_eq!(player.frame_index(), 1);
    player.pause();
    assert_eq!(player.state(), PlaybackState::Paused);
    assert_eq!(player.advance_ms(&doc, 500).frame_index, 1);
    player.stop(&doc);
    assert_eq!(player.state(), PlaybackState::Stopped);
    assert_eq!(player.frame_index(), 0);
    assert_eq!(player.accumulated_ms(), 0);
}

#[test]
fn slice_api_handles_zero_duration_frames_and_empty_slices_safely() {
    let frames = vec![
        Frame {
            id: FrameId(1),
            duration_ms: 0,
        },
        Frame {
            id: FrameId(2),
            duration_ms: 0,
        },
    ];
    let tags = vec![AnimationTag {
        name: String::from("zero"),
        from_frame: 0,
        to_frame: 1,
        direction: TagDirection::Forward,
    }];

    let mut player = TimelinePlayer::new();
    player.play();
    // Each 0ms frame floors to 1ms, so 3ms -> 1 full loop (2ms) + 1ms into frame 1.
    let tick = player.advance_frames_ms(&frames, &tags, 3);
    assert_eq!(tick.frame_index, 1);
    assert_eq!(tick.frame_id, Some(FrameId(2)));
    assert_eq!(tick.loops_completed, 1);

    // Empty frame slice never panics; transitioning from Some(FrameId) -> None reports changed,
    // and subsequent empty ticks report unchanged.
    let empty_tick = player.advance_frames_ms(&[], &[], 100);
    assert_eq!(empty_tick.frame_index, 0);
    assert_eq!(empty_tick.frame_id, None);
    assert!(empty_tick.frame_changed);
    let empty_tick2 = player.advance_frames_ms(&[], &[], 100);
    assert!(!empty_tick2.frame_changed);
}

#[test]
fn review_regressions_set_direction_preserves_active_tag_and_live_delete_updates_frame_id() {
    let mut doc = doc_with_durations(&[100, 100, 100, 100]);
    doc.add_tag("run", 1, 3, TagDirection::Forward)
        .expect("add run");

    let mut player = TimelinePlayer::new();
    player.set_tag(&doc, Some("run")).expect("set run");
    player.play();
    let _ = player.advance_ms(&doc, 140); // now on frame 2, accumulated 40ms
    assert_eq!(player.frame_index(), 2);
    assert_eq!(player.accumulated_ms(), 40);

    // Changing fallback direction must not restart an active tag.
    player.set_direction(&doc, TagDirection::Reverse);
    assert_eq!(player.frame_index(), 2);
    assert_eq!(player.accumulated_ms(), 40);

    // Deleting current frame 2 shifts frame 3 into index 2; sync must detect FrameId change
    // and clear stale accumulated_ms.
    let old_id = player.frame_id();
    doc.remove_frame(2).expect("remove frame 2");
    let tick = player.sync(&doc);
    assert_eq!(tick.frame_index, 2);
    assert_ne!(tick.frame_id, old_id);
    assert!(tick.frame_changed);
    assert_eq!(player.accumulated_ms(), 0);
}
