#![cfg(feature = "sim")]

#[test]
fn native_pix03_event_log_replay_is_deterministic() {
    let h1 = owo_pixel_core::sim::command_bus_replay_parity_hash();
    let h2 = owo_pixel_core::sim::command_bus_replay_parity_hash();
    assert_eq!(h1, h2);

    let hex: String = h1.iter().map(|b| format!("{b:02x}")).collect();
    println!("NATIVE_PIX03_REPLAY_BLAKE3={hex}");
}
