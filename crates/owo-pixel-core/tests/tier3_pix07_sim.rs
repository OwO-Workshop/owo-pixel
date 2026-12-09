#[cfg(feature = "sim")]
#[test]
fn pix07_timeline_playback_native_hash_is_deterministic() {
    let h1 = owo_pixel_core::sim::timeline_playback_parity_hash();
    let h2 = owo_pixel_core::sim::timeline_playback_parity_hash();
    assert_eq!(h1, h2);

    let mut hex = String::with_capacity(64);
    for b in h1 {
        use core::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    println!("NATIVE_PIX07_TIMELINE_BLAKE3={hex}");
}
