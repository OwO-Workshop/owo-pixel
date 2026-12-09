//! Tier 3 (Sim, 2-10 s) native BLAKE3 parity test (`--features sim`).
//!
//! Emits `NATIVE_PARITY_BLAKE3=<hex>` for `scripts/verify-pix-06.py` to compare
//! bit-for-bit against the `wasm32-unknown-unknown` build.

#![cfg(feature = "sim")]

use owo_pixel_procgen::sim::all_presets_parity_hash;

fn to_hex(bytes: &[u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

#[test]
fn native_all_presets_blake3_is_repeatable() {
    let h1 = all_presets_parity_hash();
    let h2 = all_presets_parity_hash();
    assert_eq!(h1, h2, "sim parity hash must be strictly deterministic");
    println!("NATIVE_PARITY_BLAKE3={}", to_hex(&h1));
}
