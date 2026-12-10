//! Tier 1 unit tests for issue #34: core layer deletion invariants, layer renaming,
//! `PixelCommand::RenameLayer` undo/redo/replay, and blend-mode determinism.

use owo_pixel_core::{
    ActorId, BlendMode, CanvasSize, ColorMode, CommandBus, CoreError, Document, HistoryLimits,
    LayerId, LayerKind, MAX_LAYER_NAME_LEN, PixelCommand, Rgba8, blend_pixel,
};

fn make_doc() -> Document {
    Document::new(CanvasSize::new(16, 16).expect("size"), ColorMode::Rgba32).expect("doc")
}

#[test]
fn remove_layer_rejects_last_remaining_layer() {
    let mut doc = make_doc();
    let only_layer = doc.root_layers()[0];
    assert_eq!(
        doc.remove_layer(only_layer),
        Err(CoreError::CannotDeleteLastLayer)
    );
    assert_eq!(doc.layer_count(), 1);
}

#[test]
fn remove_layer_rejects_group_covering_all_layers() {
    let mut doc = make_doc();
    let initial = doc.root_layers()[0];
    let group = doc
        .add_layer("Group", LayerKind::Group, None)
        .expect("add group");
    doc.reorder_layer(initial, Some(group), 0)
        .expect("move initial into group");
    assert_eq!(doc.root_layers(), &[group]);
    assert_eq!(
        doc.remove_layer(group),
        Err(CoreError::CannotDeleteLastLayer)
    );
    assert_eq!(doc.layer_count(), 2);
}

#[test]
fn remove_layer_rejects_locked_layer_and_locked_ancestors_or_descendants() {
    let mut doc = make_doc();
    let l1 = doc.root_layers()[0];
    let l2 = doc
        .add_layer("Layer 2", LayerKind::Image, None)
        .expect("add l2");
    doc.set_layer_locked(l2, true).expect("lock l2");
    assert_eq!(doc.remove_layer(l2), Err(CoreError::LayerLocked(l2)));

    // Locked group blocks removing its child
    let grp = doc
        .add_layer("Grp", LayerKind::Group, None)
        .expect("add grp");
    let child = doc
        .add_layer("Child", LayerKind::Image, Some(grp))
        .expect("add child");
    doc.set_layer_locked(grp, true).expect("lock grp");
    assert_eq!(doc.remove_layer(child), Err(CoreError::LayerLocked(child)));

    // Unlocked group with locked child blocks removing the group
    doc.set_layer_locked(grp, false).expect("unlock grp");
    doc.set_layer_locked(child, true).expect("lock child");
    assert_eq!(doc.remove_layer(grp), Err(CoreError::LayerLocked(child)));

    // Unlocking allows removal while keeping l1 intact
    doc.set_layer_locked(child, false).expect("unlock child");
    doc.set_layer_locked(l2, false).expect("unlock l2");
    doc.remove_layer(grp).expect("remove grp");
    doc.remove_layer(l2).expect("remove l2");
    assert_eq!(doc.root_layers(), &[l1]);
    assert_eq!(doc.layer_count(), 1);
}

#[test]
fn rename_layer_validates_lock_name_and_existence() {
    let mut doc = make_doc();
    let l1 = doc.root_layers()[0];

    doc.rename_layer(l1, "  Hero Sprite  ")
        .expect("rename valid");
    assert_eq!(doc.layer(l1).expect("layer").name(), "Hero Sprite");

    assert_eq!(doc.rename_layer(l1, ""), Err(CoreError::InvalidLayerName));
    assert_eq!(
        doc.rename_layer(l1, "   \t\n "),
        Err(CoreError::InvalidLayerName)
    );
    assert_eq!(
        doc.rename_layer(l1, "bad\0name"),
        Err(CoreError::InvalidLayerName)
    );
    let overlong = "a".repeat(MAX_LAYER_NAME_LEN + 1);
    assert_eq!(
        doc.rename_layer(l1, overlong),
        Err(CoreError::InvalidLayerName)
    );

    doc.set_layer_locked(l1, true).expect("lock");
    assert_eq!(
        doc.rename_layer(l1, "Blocked"),
        Err(CoreError::LayerLocked(l1))
    );
    assert_eq!(doc.layer(l1).expect("layer").name(), "Hero Sprite");

    assert_eq!(
        doc.rename_layer(LayerId(999), "Missing"),
        Err(CoreError::LayerNotFound(LayerId(999)))
    );
}

#[test]
fn rename_layer_command_round_trips_undo_redo_and_replay() {
    let doc = make_doc();
    let l1 = doc.root_layers()[0];
    let mut bus = CommandBus::new(doc, HistoryLimits::default()).expect("bus");

    let ev1 = bus
        .execute(
            ActorId::Human,
            None,
            PixelCommand::RenameLayer {
                layer_id: l1,
                name: "Foreground".into(),
            },
        )
        .expect("execute rename");
    assert_eq!(ev1.dirty_rect, None);
    assert_eq!(bus.doc().layer(l1).expect("l1").name(), "Foreground");

    let ev2 = bus.undo(ActorId::Human).expect("undo rename");
    assert_eq!(bus.doc().layer(l1).expect("l1").name(), "Layer 1");

    let ev3 = bus.redo(ActorId::Human).expect("redo rename");
    assert_eq!(bus.doc().layer(l1).expect("l1").name(), "Foreground");

    let replayed =
        CommandBus::replay_events(make_doc(), HistoryLimits::default(), &[ev1, ev2, ev3])
            .expect("replay rename");
    assert_eq!(replayed.doc().layer(l1).expect("l1").name(), "Foreground");
}

#[test]
fn blend_pixel_reference_vectors_for_all_six_modes() {
    let dst = Rgba8::new(100, 150, 200, 255);
    let src = Rgba8::new(200, 100, 80, 255);
    let modes = [
        (BlendMode::Normal, Rgba8::new(150, 125, 140, 255)),
        (BlendMode::Multiply, Rgba8::new(89, 104, 131, 255)),
        (BlendMode::Screen, Rgba8::new(161, 171, 209, 255)),
        (BlendMode::Overlay, Rgba8::new(129, 138, 190, 255)),
        (BlendMode::Add, Rgba8::new(178, 200, 228, 255)),
        (BlendMode::Subtract, Rgba8::new(50, 100, 160, 255)),
    ];
    for (mode, expected) in modes {
        let actual = blend_pixel(mode, dst, src, 128);
        assert_eq!(actual, expected, "mismatch for mode {mode:?}");
    }
}
