//! Minimal pure-Rust RFC 1321 MD5 digest for Maven wire checksums.
//!
//! Maven clients routinely request and upload `.md5` sidecar files for
//! transport compatibility. Security-sensitive verification in pnpr always uses
//! SHA digests; MD5 is computed solely to satisfy the Maven 2 wire protocol.

#[rustfmt::skip]
const SHIFTS: [u32; 64] = [
    7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22,
    5,  9, 14, 20, 5,  9, 14, 20, 5,  9, 14, 20, 5,  9, 14, 20,
    4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
    6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
];

#[rustfmt::skip]
const TABLE: [u32; 64] = [
    0xd76a_a478, 0xe8c7_b756, 0x2420_70db, 0xc1bd_ceee,
    0xf57c_0faf, 0x4787_c62a, 0xa830_4613, 0xfd46_9501,
    0x6980_98d8, 0x8b44_f7af, 0xffff_5bb1, 0x895c_d7be,
    0x6b90_1122, 0xfd98_7193, 0xa679_438e, 0x49b4_0821,
    0xf61e_2562, 0xc040_b340, 0x265e_5a51, 0xe9b6_c7aa,
    0xd62f_105d, 0x0244_1453, 0xd8a1_e681, 0xe7d3_fbc8,
    0x21e1_cde6, 0xc337_07d6, 0xf4d5_0d87, 0x455a_14ed,
    0xa9e3_e905, 0xfcef_a3f8, 0x676f_02d9, 0x8d2a_4c8a,
    0xfffa_3942, 0x8771_f681, 0x6d9d_6122, 0xfde5_380c,
    0xa4be_ea44, 0x4bde_cfa9, 0xf6bb_4b60, 0xbebf_bc70,
    0x289b_7ec6, 0xeaa1_27fa, 0xd4ef_3085, 0x0488_1d05,
    0xd9d4_d039, 0xe6db_99e5, 0x1fa2_7cf8, 0xc4ac_5665,
    0xf429_2244, 0x432a_ff97, 0xab94_23a7, 0xfc93_a039,
    0x655b_59c3, 0x8f0c_cc92, 0xffef_f47d, 0x8584_5dd1,
    0x6fa8_7e4f, 0xfe2c_e6e0, 0xa301_4314, 0x4e08_11a1,
    0xf753_7e82, 0xbd3a_f235, 0x2ad7_d2bb, 0xeb86_d391,
];

pub(crate) struct Md5Hasher {
    state: [u32; 4],
    block: [u8; 64],
    buffered: usize,
    total_bytes: u64,
}

impl Md5Hasher {
    pub(crate) const fn new() -> Self {
        Self {
            state: [0x6745_2301_u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476],
            block: [0_u8; 64],
            buffered: 0,
            total_bytes: 0,
        }
    }

    pub(crate) fn update(&mut self, mut input: &[u8]) {
        self.total_bytes = self.total_bytes.wrapping_add(input.len() as u64);
        if self.buffered > 0 {
            let needed = 64 - self.buffered;
            let take = input.len().min(needed);
            self.block[self.buffered..self.buffered + take].copy_from_slice(&input[..take]);
            self.buffered += take;
            input = &input[take..];
            if self.buffered == 64 {
                let full_block = self.block;
                compress_block(&mut self.state, &full_block);
                self.buffered = 0;
            }
        }
        let (chunks, remainder) = input.as_chunks::<64>();
        for chunk in chunks {
            compress_block(&mut self.state, chunk);
        }
        if !remainder.is_empty() {
            self.block[..remainder.len()].copy_from_slice(remainder);
            self.buffered = remainder.len();
        }
    }

    pub(crate) fn finalize(mut self) -> [u8; 16] {
        let bit_len = self.total_bytes.wrapping_mul(8);
        self.block[self.buffered] = 0x80;
        let zero_start = self.buffered + 1;
        if zero_start > 56 {
            self.block[zero_start..64].fill(0);
            compress_block(&mut self.state, &self.block);
            self.block[..56].fill(0);
        } else {
            self.block[zero_start..56].fill(0);
        }
        self.block[56..64].copy_from_slice(&bit_len.to_le_bytes());
        compress_block(&mut self.state, &self.block);

        let mut out = [0_u8; 16];
        for (chunk, word) in out
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(self.state)
        {
            *chunk = word.to_le_bytes();
        }
        out
    }
}

fn compress_block(state: &mut [u32; 4], block: &[u8; 64]) {
    let mut words = [0_u32; 16];
    for (word, chunk) in words
        .iter_mut()
        .zip(block.as_chunks::<4>().0)
    {
        *word = u32::from_le_bytes(*chunk);
    }

    let [mut word_a, mut word_b, mut word_c, mut word_d] = *state;
    for round in 0..64 {
        let (mixed, word_index) = round_step(round, word_b, word_c, word_d);
        let temp = word_d;
        word_d = word_c;
        word_c = word_b;
        let sum = word_a
            .wrapping_add(mixed)
            .wrapping_add(TABLE[round])
            .wrapping_add(words[word_index]);
        word_b = word_b.wrapping_add(sum.rotate_left(SHIFTS[round]));
        word_a = temp;
    }

    state[0] = state[0].wrapping_add(word_a);
    state[1] = state[1].wrapping_add(word_b);
    state[2] = state[2].wrapping_add(word_c);
    state[3] = state[3].wrapping_add(word_d);
}

const fn round_step(idx: usize, word_b: u32, word_c: u32, word_d: u32) -> (u32, usize) {
    match idx / 16 {
        0 => ((word_b & word_c) | (!word_b & word_d), idx),
        1 => ((word_d & word_b) | (!word_d & word_c), (5 * idx + 1) % 16),
        2 => (word_b ^ word_c ^ word_d, (3 * idx + 5) % 16),
        _ => (word_c ^ (word_b | !word_d), (7 * idx) % 16),
    }
}
