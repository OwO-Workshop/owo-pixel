use owo_pixel_core::{
    CanvasSize, ColorMode, Document, DocumentLimits, Palette, PixelValue, Rgba8, TagDirection,
};
use owo_pixel_io::{
    ASEPRITE_FRAME_MAGIC, ASEPRITE_HEADER_MAGIC, AsepriteDecodeLimits, CHUNK_CEL, CHUNK_LAYER,
    IoError, decode_aseprite, encode_aseprite,
};

struct XorShift64(u64);
impl XorShift64 {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}

fn make_seed_rgba() -> Vec<u8> {
    let mut doc = Document::new(CanvasSize::new(16, 16).unwrap(), ColorMode::Rgba32).unwrap();
    let l0 = doc.root_layers()[0];
    let f0 = doc.frames()[0].id;
    let f1 = doc.add_frame(120).unwrap();
    doc.set_pixel(l0, f0, 2, 2, PixelValue::Rgba(Rgba8::new(255, 0, 128, 255)))
        .unwrap();
    doc.link_cel(l0, f0, f1).unwrap();
    doc.add_tag("walk", 0, 1, TagDirection::Forward).unwrap();
    encode_aseprite(&doc).unwrap()
}

fn make_seed_indexed() -> Vec<u8> {
    let mut doc = Document::new(CanvasSize::new(16, 16).unwrap(), ColorMode::Indexed8).unwrap();
    doc.set_palette(
        Palette::new(
            ColorMode::Indexed8,
            vec![
                Rgba8::TRANSPARENT,
                Rgba8::new(10, 20, 30, 255),
                Rgba8::new(240, 200, 100, 255),
            ],
            Some(0),
        )
        .unwrap(),
    )
    .unwrap();
    let l0 = doc.root_layers()[0];
    let f0 = doc.frames()[0].id;
    doc.set_pixel(l0, f0, 5, 5, PixelValue::Index(1)).unwrap();
    doc.set_pixel(l0, f0, 6, 6, PixelValue::Index(2)).unwrap();
    encode_aseprite(&doc).unwrap()
}

fn make_cycle_fixture(len: u16) -> Vec<u8> {
    let mut layer_p = Vec::new();
    layer_p.extend_from_slice(&3u16.to_le_bytes()); // visible+editable
    layer_p.extend_from_slice(&0u16.to_le_bytes()); // image
    layer_p.extend_from_slice(&0u16.to_le_bytes()); // child_level
    layer_p.extend_from_slice(&0u16.to_le_bytes());
    layer_p.extend_from_slice(&0u16.to_le_bytes());
    layer_p.extend_from_slice(&0u16.to_le_bytes());
    layer_p.push(255);
    layer_p.extend_from_slice(&[0u8; 3]);
    layer_p.extend_from_slice(&2u16.to_le_bytes());
    layer_p.extend_from_slice(b"L0");
    let mut layer_chunk = Vec::new();
    layer_chunk.extend_from_slice(&((6 + layer_p.len()) as u32).to_le_bytes());
    layer_chunk.extend_from_slice(&CHUNK_LAYER.to_le_bytes());
    layer_chunk.extend_from_slice(&layer_p);

    let mut frames = Vec::new();
    for i in 0..len {
        let next = (i + 1) % len;
        let mut cel_p = Vec::new();
        cel_p.extend_from_slice(&0u16.to_le_bytes());
        cel_p.extend_from_slice(&0i16.to_le_bytes());
        cel_p.extend_from_slice(&0i16.to_le_bytes());
        cel_p.push(255);
        cel_p.extend_from_slice(&1u16.to_le_bytes()); // linked
        cel_p.extend_from_slice(&0i16.to_le_bytes());
        cel_p.extend_from_slice(&[0u8; 5]);
        cel_p.extend_from_slice(&next.to_le_bytes());
        let mut cel_chunk = Vec::new();
        cel_chunk.extend_from_slice(&((6 + cel_p.len()) as u32).to_le_bytes());
        cel_chunk.extend_from_slice(&CHUNK_CEL.to_le_bytes());
        cel_chunk.extend_from_slice(&cel_p);

        let chunks: Vec<&[u8]> = if i == 0 {
            vec![&layer_chunk, &cel_chunk]
        } else {
            vec![&cel_chunk]
        };
        let body_len: usize = chunks.iter().map(|c| c.len()).sum();
        let mut f = Vec::new();
        f.extend_from_slice(&((16 + body_len) as u32).to_le_bytes());
        f.extend_from_slice(&ASEPRITE_FRAME_MAGIC.to_le_bytes());
        f.extend_from_slice(&(chunks.len() as u16).to_le_bytes());
        f.extend_from_slice(&100u16.to_le_bytes());
        f.extend_from_slice(&[0u8; 2]);
        f.extend_from_slice(&(chunks.len() as u32).to_le_bytes());
        for c in chunks {
            f.extend_from_slice(c);
        }
        frames.push(f);
    }

    let total = (128 + frames.iter().map(Vec::len).sum::<usize>()) as u32;
    let mut out = Vec::with_capacity(total as usize);
    out.extend_from_slice(&total.to_le_bytes());
    out.extend_from_slice(&ASEPRITE_HEADER_MAGIC.to_le_bytes());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&100u16.to_le_bytes());
    out.extend_from_slice(&[0u8; 108]);
    for f in frames {
        out.extend_from_slice(&f);
    }
    out
}

#[test]
fn fuzz_100k_aseprite_malformed_streams_and_cycles() {
    let seed_rgba = make_seed_rgba();
    let seed_idx = make_seed_indexed();
    let limits = AsepriteDecodeLimits {
        document: DocumentLimits::new(128, 128, 32, 16).unwrap(),
        max_decompressed_cel_bytes: 64 * 1024,
        max_file_bytes: 64 * 1024,
        max_tags: 16,
        max_palette_entries: 256,
        max_chunks_per_frame: 64,
        max_total_chunks: 256,
    };

    // 1. Multi-hop linked cel cycles (1-cycle through 6-cycle) must all be strictly rejected.
    for cycle_len in 1..=6u16 {
        let cyc = make_cycle_fixture(cycle_len);
        let err = decode_aseprite(&cyc, &limits).expect_err("linked cel cycle must be rejected");
        assert!(matches!(
            err,
            IoError::InvalidFormat {
                context: "cyclic_linked_cel"
            }
        ));
    }

    // 2. 100,000+ deterministic fuzz mutations across header, frames, chunks, zlib streams, and lengths.
    let mut rng = XorShift64(0x0F09_A5E0_F1FA_2005);
    let mut ops: usize = 0;

    for i in 0..100_000usize {
        let base = if (i & 1) == 0 { &seed_rgba } else { &seed_idx };
        let mut buf = base.clone();
        let mode = (rng.next() % 6) as u8;

        match mode {
            0 => {
                // Single-byte flip (fixing header file_size so parser reaches inner chunks/zlib).
                let idx = (rng.next() as usize) % buf.len();
                buf[idx] ^= (1u8).wrapping_shl((rng.next() & 7) as u32);
                let sz = (buf.len() as u32).to_le_bytes();
                buf[0..4].copy_from_slice(&sz);
            }
            1 => {
                // Multi-byte mutation in frame/chunk/zlib body.
                for _ in 0..4 {
                    let idx = 128 + ((rng.next() as usize) % (buf.len() - 128));
                    buf[idx] = (rng.next() & 0xFF) as u8;
                }
            }
            2 => {
                // Truncation at arbitrary offset.
                let new_len = (rng.next() as usize) % buf.len();
                buf.truncate(new_len);
                if buf.len() >= 4 {
                    let sz = (buf.len() as u32).to_le_bytes();
                    buf[0..4].copy_from_slice(&sz);
                }
            }
            3 => {
                // Header dimension / frame_count / bpp bomb.
                let field_off = match rng.next() % 4 {
                    0 => 6,  // frame_count
                    1 => 8,  // width
                    2 => 10, // height
                    _ => 12, // bpp
                };
                let evil = [0x00, 0xFF, 0xFFFFu16, 4096][(rng.next() as usize) % 4];
                buf[field_off..field_off + 2].copy_from_slice(&evil.to_le_bytes());
            }
            4 => {
                // Corrupt chunk size field inside frame 0 (first chunk starts at 128 + 16 = 144).
                if buf.len() > 148 {
                    let bad_sz = [0u32, 3, 5, 0xFFFF_FFFF, 999_999][(rng.next() as usize) % 5];
                    buf[144..148].copy_from_slice(&bad_sz.to_le_bytes());
                }
            }
            _ => {
                // Completely random short buffer with valid magic & file_size.
                let len = 128 + ((rng.next() as usize) % 128);
                buf.resize(len, 0);
                for byte in &mut buf[6..] {
                    *byte = (rng.next() & 0xFF) as u8;
                }
                let sz = (buf.len() as u32).to_le_bytes();
                buf[0..4].copy_from_slice(&sz);
                buf[4..6].copy_from_slice(&ASEPRITE_HEADER_MAGIC.to_le_bytes());
            }
        }

        // Must never panic; if a mutation happens to remain valid, its document invariants must hold.
        if let Ok(out) = decode_aseprite(&buf, &limits) {
            out.document
                .validate_invariants()
                .expect("decoded doc must always satisfy core invariants");
        }
        ops += 1;
    }

    assert_eq!(ops, 100_000);
}
