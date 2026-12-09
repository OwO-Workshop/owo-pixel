#![cfg(feature = "sim")]

use owo_pixel_core::sim::toolset_replay_parity_hash;

fn to_hex(bytes: &[u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

#[test]
fn scripted_tool_chain_replay_hash_is_deterministic() {
    let h1 = toolset_replay_parity_hash();
    let h2 = toolset_replay_parity_hash();
    assert_eq!(
        h1, h2,
        "PIX-05 tool-chain replay hash must be deterministic"
    );
    println!("NATIVE_PIX05_TOOLSET_BLAKE3={}", to_hex(&h1));
}
