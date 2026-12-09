//! Deterministic pure-integer PRNGs (`SplitMix64`, `ChaCha8Rng`) and lattice hashing.
//!
//! Zero OS entropy, zero floats, bit-identical across all targets.

use crate::I16F16;

/// Deterministic 64-bit SplitMix64 generator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    #[inline]
    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    #[inline]
    pub const fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        mix64(self.state)
    }

    #[inline]
    pub const fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }
}

/// Finalizer avalanche function from SplitMix64.
#[inline]
pub const fn mix64(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Deterministic 2D integer lattice hash using SplitMix64 avalanche mixing.
#[inline]
pub const fn hash_lattice_2d(seed: u64, ix: i32, iy: i32) -> u64 {
    let x = (ix as u32) as u64;
    let y = (iy as u32) as u64;
    let mixed = seed
        .wrapping_add(x.wrapping_mul(0x9E37_79B9_7F4A_7C15))
        .wrapping_add(y.wrapping_mul(0xBF58_476D_1CE4_E5B9));
    mix64(mixed)
}

/// RFC 8439 ChaCha8 deterministic stream PRNG (8 rounds = 4 double-rounds).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChaCha8Rng {
    state: [u32; 16],
    buffer: [u32; 16],
    index: usize,
}

impl ChaCha8Rng {
    const CONSTANTS: [u32; 4] = [0x6170_7865, 0x3320_646E, 0x7962_2D32, 0x6B20_6574];

    /// Seed a `ChaCha8Rng` deterministically from a `u64` via `SplitMix64`.
    pub fn seed_from_u64(seed: u64) -> Self {
        let mut sm = SplitMix64::new(seed);
        let mut key = [0u32; 8];
        for word in &mut key {
            *word = sm.next_u32();
        }
        Self::from_key(key, [0, 0, 0])
    }

    /// Construct directly from a 256-bit key and 96-bit nonce.
    pub const fn from_key(key: [u32; 8], nonce: [u32; 3]) -> Self {
        let state = [
            Self::CONSTANTS[0],
            Self::CONSTANTS[1],
            Self::CONSTANTS[2],
            Self::CONSTANTS[3],
            key[0],
            key[1],
            key[2],
            key[3],
            key[4],
            key[5],
            key[6],
            key[7],
            0,
            nonce[0],
            nonce[1],
            nonce[2],
        ];
        Self {
            state,
            buffer: [0u32; 16],
            index: 16,
        }
    }

    /// Generate the next deterministic `u32`.
    pub fn next_u32(&mut self) -> u32 {
        if self.index >= 16 {
            self.refill();
        }
        let val = self.buffer[self.index];
        self.index += 1;
        val
    }

    /// Generate the next deterministic `u64`.
    pub fn next_u64(&mut self) -> u64 {
        let lo = u64::from(self.next_u32());
        let hi = u64::from(self.next_u32());
        lo | (hi << 32)
    }

    /// Generate a uniform `I16F16` value in `[0, ONE)`.
    pub fn next_i16f16_unit(&mut self) -> I16F16 {
        I16F16::from_bits((self.next_u32() >> 16) as i32)
    }

    fn refill(&mut self) {
        let mut x = self.state;
        for _ in 0..4 {
            // Column rounds.
            quarter_round(&mut x, 0, 4, 8, 12);
            quarter_round(&mut x, 1, 5, 9, 13);
            quarter_round(&mut x, 2, 6, 10, 14);
            quarter_round(&mut x, 3, 7, 11, 15);
            // Diagonal rounds.
            quarter_round(&mut x, 0, 5, 10, 15);
            quarter_round(&mut x, 1, 6, 11, 12);
            quarter_round(&mut x, 2, 7, 8, 13);
            quarter_round(&mut x, 3, 4, 9, 14);
        }
        for (out, (xi, si)) in self.buffer.iter_mut().zip(x.iter().zip(self.state.iter())) {
            *out = xi.wrapping_add(*si);
        }
        self.state[12] = self.state[12].wrapping_add(1);
        if self.state[12] == 0 {
            self.state[13] = self.state[13].wrapping_add(1);
        }
        self.index = 0;
    }
}

#[inline]
fn quarter_round(x: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    x[a] = x[a].wrapping_add(x[b]);
    x[d] ^= x[a];
    x[d] = x[d].rotate_left(16);

    x[c] = x[c].wrapping_add(x[d]);
    x[b] ^= x[c];
    x[b] = x[b].rotate_left(12);

    x[a] = x[a].wrapping_add(x[b]);
    x[d] ^= x[a];
    x[d] = x[d].rotate_left(8);

    x[c] = x[c].wrapping_add(x[d]);
    x[b] ^= x[c];
    x[b] = x[b].rotate_left(7);
}
