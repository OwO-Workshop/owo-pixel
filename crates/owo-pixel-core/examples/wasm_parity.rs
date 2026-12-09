//! Minimal cdylib entrypoint for Tier 3 Sim `wasm32-unknown-unknown` == native BLAKE3 parity.

/// Return the `word_idx`-th little-endian `u32` (`0..8`) of the canonical 32-byte BLAKE3 parity hash.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn parity_hash_word(word_idx: u32) -> u32 {
    let hash = owo_pixel_core::sim::multi_layer_parity_hash();
    let idx = (word_idx as usize).min(7) * 4;
    u32::from_le_bytes([hash[idx], hash[idx + 1], hash[idx + 2], hash[idx + 3]])
}

/// Return the `word_idx`-th little-endian `u32` (`0..8`) of the `PIX-03` event-log replay parity hash.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn pix03_replay_hash_word(word_idx: u32) -> u32 {
    let hash = owo_pixel_core::sim::command_bus_replay_parity_hash();
    let idx = (word_idx as usize).min(7) * 4;
    u32::from_le_bytes([hash[idx], hash[idx + 1], hash[idx + 2], hash[idx + 3]])
}

/// Return the `word_idx`-th little-endian `u32` (`0..8`) of the `PIX-05` toolset replay parity hash.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn pix05_toolset_hash_word(word_idx: u32) -> u32 {
    let hash = owo_pixel_core::sim::toolset_replay_parity_hash();
    let idx = (word_idx as usize).min(7) * 4;
    u32::from_le_bytes([hash[idx], hash[idx + 1], hash[idx + 2], hash[idx + 3]])
}

/// Return the `word_idx`-th little-endian `u32` (`0..8`) of the `PIX-07` timeline playback parity hash.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn pix07_timeline_hash_word(word_idx: u32) -> u32 {
    let hash = owo_pixel_core::sim::timeline_playback_parity_hash();
    let idx = (word_idx as usize).min(7) * 4;
    u32::from_le_bytes([hash[idx], hash[idx + 1], hash[idx + 2], hash[idx + 3]])
}
