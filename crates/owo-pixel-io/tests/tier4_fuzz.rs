use owo_pixel_core::{CanvasSize, ColorMode, Document, PixelValue, Rgba8};
use owo_pixel_io::{
    DEFAULT_MAX_DECOMPRESSED_CEL_BYTES, IoError, OPIX_MAGIC_V1, OpixDecodeLimits, OpixMetadata,
    decode_opix, encode_opix,
};

struct XorShift64(u64);

impl XorShift64 {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn next_usize(&mut self, upper: usize) -> usize {
        if upper == 0 {
            0
        } else {
            (self.next_u64() as usize) % upper
        }
    }
}

fn seal_with_digest(mut payload: Vec<u8>) -> Vec<u8> {
    let digest = blake3::hash(&payload);
    payload.extend_from_slice(digest.as_bytes());
    payload
}

fn build_zip_bomb_payload() -> Vec<u8> {
    // 5 cels of 2048x2048 RGBA32 = 5 * 16 MiB = 80 MiB (> 64 MiB budget),
    // compressed from all-zero bytes into a few KiB of valid LZ4!
    let cel_w: u16 = 2048;
    let cel_h: u16 = 2048;
    let uncompressed_len: u32 = u32::from(cel_w) * u32::from(cel_h) * 4;
    let zeros = vec![0u8; uncompressed_len as usize];
    let compressed = lz4_flex::block::compress(&zeros);
    let compressed_len = compressed.len() as u32;

    let mut p = Vec::new();
    p.extend_from_slice(OPIX_MAGIC_V1);
    p.extend_from_slice(&cel_w.to_le_bytes()); // width
    p.extend_from_slice(&cel_h.to_le_bytes()); // height
    p.push(2); // Rgba32
    p.push(0); // flags
    p.push(0); // transparent_flag
    p.push(0); // transparent_idx
    p.extend_from_slice(&0u16.to_le_bytes()); // palette_len
    p.extend_from_slice(&1u16.to_le_bytes()); // layer_count
    p.extend_from_slice(&5u16.to_le_bytes()); // frame_count
    p.extend_from_slice(&0u16.to_le_bytes()); // tag_count
    p.extend_from_slice(&5u32.to_le_bytes()); // cel_data_count (5 * 16 MiB = 80 MiB)
    p.extend_from_slice(&5u32.to_le_bytes()); // cel_count
    p.extend_from_slice(&0u32.to_le_bytes()); // metadata_count

    // 1 image layer.
    p.extend_from_slice(&(-1i32).to_le_bytes());
    p.push(0); // Image
    p.push(1); // visible
    p.push(255); // opacity
    p.push(0); // Normal
    p.extend_from_slice(&1u16.to_le_bytes());
    p.push(b'L');

    // 5 frames.
    for _ in 0..5 {
        p.extend_from_slice(&100u32.to_le_bytes());
    }

    // 5 compressed 16 MiB cels.
    for _ in 0..5 {
        p.extend_from_slice(&cel_w.to_le_bytes());
        p.extend_from_slice(&cel_h.to_le_bytes());
        p.extend_from_slice(&uncompressed_len.to_le_bytes());
        p.extend_from_slice(&compressed_len.to_le_bytes());
        p.extend_from_slice(&compressed);
    }

    // 5 cel placements.
    for frame_idx in 0u16..5 {
        p.extend_from_slice(&0u16.to_le_bytes());
        p.extend_from_slice(&frame_idx.to_le_bytes());
        p.extend_from_slice(&0i32.to_le_bytes());
        p.extend_from_slice(&0i32.to_le_bytes());
        p.push(255);
        p.extend_from_slice(&u32::from(frame_idx).to_le_bytes());
    }

    seal_with_digest(p)
}

#[test]
fn rejects_zip_bomb_and_forged_headers_without_oom_or_panic() {
    let bomb = build_zip_bomb_payload();
    // Compressed bomb is tiny (< 512 KiB) yet claims 80 MiB decompressed (> 64 MiB cap).
    assert!(bomb.len() < 512 * 1024);
    let err = decode_opix(&bomb, &OpixDecodeLimits::default())
        .expect_err("zip bomb must be rejected before exceeding 64 MiB");
    assert!(matches!(
        err,
        IoError::LimitExceeded {
            kind: "decompressed_cel_bytes",
            limit,
            ..
        } if limit == DEFAULT_MAX_DECOMPRESSED_CEL_BYTES
    ));

    // Forged header claiming 65535 layers / 65535 frames / u32::MAX cels in 34 bytes.
    let mut forged = Vec::new();
    forged.extend_from_slice(OPIX_MAGIC_V1);
    forged.extend_from_slice(&64u16.to_le_bytes());
    forged.extend_from_slice(&64u16.to_le_bytes());
    forged.push(2);
    forged.push(0);
    forged.push(0);
    forged.push(0);
    forged.extend_from_slice(&0u16.to_le_bytes());
    forged.extend_from_slice(&u16::MAX.to_le_bytes());
    forged.extend_from_slice(&u16::MAX.to_le_bytes());
    forged.extend_from_slice(&u16::MAX.to_le_bytes());
    forged.extend_from_slice(&u32::MAX.to_le_bytes());
    forged.extend_from_slice(&u32::MAX.to_le_bytes());
    forged.extend_from_slice(&u32::MAX.to_le_bytes());
    let forged = seal_with_digest(forged);
    assert!(matches!(
        decode_opix(&forged, &OpixDecodeLimits::default()),
        Err(IoError::LimitExceeded { kind: "layers", .. })
    ));

    // Memory-amplification attack: 1 cel_data reused across 2 frames with different x offsets.
    let raw = [255u8, 0, 0, 255];
    let compressed = lz4_flex::block::compress(&raw);
    let mut amp = Vec::new();
    amp.extend_from_slice(OPIX_MAGIC_V1);
    amp.extend_from_slice(&16u16.to_le_bytes()); // width
    amp.extend_from_slice(&16u16.to_le_bytes()); // height
    amp.push(2); // Rgba32
    amp.push(0); // flags
    amp.push(0); // transparent_flag
    amp.push(0); // transparent_idx
    amp.extend_from_slice(&0u16.to_le_bytes()); // palette_len
    amp.extend_from_slice(&1u16.to_le_bytes()); // layer_count
    amp.extend_from_slice(&2u16.to_le_bytes()); // frame_count
    amp.extend_from_slice(&0u16.to_le_bytes()); // tag_count
    amp.extend_from_slice(&1u32.to_le_bytes()); // cel_data_count
    amp.extend_from_slice(&2u32.to_le_bytes()); // cel_count
    amp.extend_from_slice(&0u32.to_le_bytes()); // metadata_count
    // 1 image layer
    amp.extend_from_slice(&(-1i32).to_le_bytes());
    amp.push(0);
    amp.push(1);
    amp.push(255);
    amp.push(0);
    amp.extend_from_slice(&1u16.to_le_bytes());
    amp.push(b'L');
    // 2 frames
    amp.extend_from_slice(&100u32.to_le_bytes());
    amp.extend_from_slice(&100u32.to_le_bytes());
    // 1 cel_data (1x1 RGBA32)
    amp.extend_from_slice(&1u16.to_le_bytes());
    amp.extend_from_slice(&1u16.to_le_bytes());
    amp.extend_from_slice(&4u32.to_le_bytes());
    amp.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
    amp.extend_from_slice(&compressed);
    // 2 placements referencing data_idx=0 with different x (0 vs 1)
    amp.extend_from_slice(&0u16.to_le_bytes());
    amp.extend_from_slice(&0u16.to_le_bytes());
    amp.extend_from_slice(&0i32.to_le_bytes());
    amp.extend_from_slice(&0i32.to_le_bytes());
    amp.push(255);
    amp.extend_from_slice(&0u32.to_le_bytes());
    amp.extend_from_slice(&0u16.to_le_bytes());
    amp.extend_from_slice(&1u16.to_le_bytes());
    amp.extend_from_slice(&1i32.to_le_bytes()); // different x!
    amp.extend_from_slice(&0i32.to_le_bytes());
    amp.push(255);
    amp.extend_from_slice(&0u32.to_le_bytes());
    let amp = seal_with_digest(amp);
    assert!(matches!(
        decode_opix(&amp, &OpixDecodeLimits::default()),
        Err(IoError::InvalidFormat {
            context: "cel_data_reused_across_layers_or_offsets",
        })
    ));
}

#[test]
fn fuzz_decoder_105k_ops_truncated_mutated_and_re_signed_inputs_never_panic() {
    let mut doc =
        Document::new(CanvasSize::new(16, 16).expect("size"), ColorMode::Rgba32).expect("doc");
    let lid = doc.root_layers()[0];
    let fid = doc.frame_id(0).expect("f0");
    doc.set_pixel(
        lid,
        fid,
        3,
        4,
        PixelValue::Rgba(Rgba8::new(12, 34, 56, 255)),
    )
    .expect("px");
    let mut meta = OpixMetadata::new();
    meta.insert("seed".to_string(), "123".to_string());
    let seed_bytes = encode_opix(&doc, &meta).expect("encode");

    let limits = OpixDecodeLimits {
        max_decompressed_cel_bytes: 1024 * 1024,
        ..OpixDecodeLimits::default()
    };

    // 1. Every prefix truncation of a valid file must fail cleanly.
    for cut in 0..seed_bytes.len() {
        assert!(decode_opix(&seed_bytes[..cut], &limits).is_err());
    }

    // 2. 105,000 deterministic fuzz mutations (mix of raw corruptions and re-signed payloads
    //    so mutations reach deep into header, section, LZ4, and UTF-8 parsing).
    let mut rng = XorShift64(0x0F15_DEAD_BEEF_CAFE);
    let mut work = Vec::with_capacity(seed_bytes.len() + 64);

    for i in 0..105_000usize {
        work.clear();
        work.extend_from_slice(&seed_bytes);

        let mode = i % 5;
        match mode {
            0 => {
                // Single or multi-byte random flip in payload, re-signed to bypass BLAKE3 gate.
                let body_len = work.len() - 32;
                let flips = 1 + rng.next_usize(4);
                for _ in 0..flips {
                    let pos = rng.next_usize(body_len);
                    work[pos] ^= (rng.next_u64() as u8) | 1;
                }
                let digest = blake3::hash(&work[..body_len]);
                work[body_len..].copy_from_slice(digest.as_bytes());
            }
            1 => {
                // Truncate payload to random length and re-sign.
                let cut = rng.next_usize(work.len() - 32);
                work.truncate(cut);
                let digest = blake3::hash(&work);
                work.extend_from_slice(digest.as_bytes());
            }
            2 => {
                // Corrupt header count fields specifically and re-sign.
                let body_len = work.len() - 32;
                let pos = 6 + rng.next_usize(28);
                if pos < body_len {
                    work[pos] = rng.next_u64() as u8;
                    if pos + 1 < body_len {
                        work[pos + 1] = rng.next_u64() as u8;
                    }
                }
                let digest = blake3::hash(&work[..body_len]);
                work[body_len..].copy_from_slice(digest.as_bytes());
            }
            3 => {
                // Random garbage buffer of length 0..128.
                let len = rng.next_usize(128);
                work.resize(len, 0);
                for b in &mut work {
                    *b = rng.next_u64() as u8;
                }
            }
            _ => {
                // Append trailing bytes before digest and re-sign.
                let body_len = work.len() - 32;
                work.truncate(body_len);
                let extra = 1 + rng.next_usize(16);
                for _ in 0..extra {
                    work.push(rng.next_u64() as u8);
                }
                let digest = blake3::hash(&work);
                work.extend_from_slice(digest.as_bytes());
            }
        }

        // Must never panic or OOM; if a mutation accidentally produces a valid document,
        // its invariants must still hold.
        if let Ok(project) = decode_opix(&work, &limits) {
            project
                .document
                .validate_invariants()
                .expect("decoded document must satisfy invariants");
        }
    }
}
