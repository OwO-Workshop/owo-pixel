//! Minimal cdylib entrypoint for Tier 3 Sim `wasm32-unknown-unknown` == native BLAKE3 parity.

use std::sync::OnceLock;

/// Return the `word_idx`-th little-endian `u32` (`0..8`) of the canonical 32-byte BLAKE3 parity hash.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn parity_hash_word(word_idx: u32) -> u32 {
    static HASH: OnceLock<[u8; 32]> = OnceLock::new();
    let hash = HASH.get_or_init(owo_pixel_procgen::sim::all_presets_parity_hash);
    let idx = (word_idx as usize).min(7) * 4;
    u32::from_le_bytes([hash[idx], hash[idx + 1], hash[idx + 2], hash[idx + 3]])
}
