#![cfg(feature = "sim")]

#[test]
fn native_sim_parity_hash_is_deterministic() {
    let h1 = owo_pixel_core::sim::multi_layer_parity_hash();
    let h2 = owo_pixel_core::sim::multi_layer_parity_hash();
    assert_eq!(h1, h2);

    // Emit canonical hex digest when run with `--nocapture` for Tier 3 cross-target verification.
    let hex: String = h1.iter().map(|b| format!("{b:02x}")).collect();
    println!("NATIVE_PARITY_BLAKE3={hex}");
}
