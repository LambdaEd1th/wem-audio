const IMA_STEP_TABLE: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];

const IMA_INDEX_TABLE: [i8; 16] = [-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8];

#[derive(Clone, Copy)]
struct State {
    predictor: i16,
    index: usize,
}

impl State {
    fn advance(&mut self, code: u8, xbox: bool) -> i16 {
        let step = IMA_STEP_TABLE[self.index];
        let magnitude = i32::from(code & 7);
        let delta = if xbox {
            // The oldest Xbox layout rounds each component separately.
            (step >> 3)
                + (magnitude & 1) * (step >> 2)
                + ((magnitude >> 1) & 1) * (step >> 1)
                + (magnitude >> 2) * step
        } else {
            ((2 * magnitude + 1) * step) >> 3
        };
        self.predictor =
            super::clamp(i32::from(self.predictor) + if code & 8 == 0 { delta } else { -delta });
        self.index = self
            .index
            .saturating_add_signed(IMA_INDEX_TABLE[usize::from(code)] as isize)
            .min(88);
        self.predictor
    }
}

#[cfg(feature = "transcode")]
pub(super) fn decode(block: &[u8], out: &mut [i16], endian: crate::RiffEndian, xbox: bool) {
    let mut state = State {
        predictor: endian.read_u16([block[0], block[1]]) as i16,
        index: (block[2] as i8).clamp(0, 88) as usize,
    };
    out[0] = state.predictor;
    for (i, sample) in out[1..].iter_mut().enumerate() {
        *sample = state.advance(super::nibble(&block[4..], i), xbox);
    }
}

pub(super) fn encode(samples: &[i16], block: &mut [u8]) {
    let first_delta = i32::from(samples[0].abs_diff(samples[1]));
    let mut state = State {
        predictor: samples[0],
        index: IMA_STEP_TABLE
            .partition_point(|&step| step < first_delta)
            .min(88),
    };
    block[..2].copy_from_slice(&state.predictor.to_le_bytes());
    block[2] = state.index as u8;
    for (i, &sample) in samples[1..].iter().enumerate() {
        let distance = i32::from(sample) - i32::from(state.predictor);
        let magnitude = (distance.abs() * 4 / IMA_STEP_TABLE[state.index]).min(7);
        let code = magnitude as u8 | if distance < 0 { 8 } else { 0 };
        state.advance(code, false);
        // 63 codes, so the low half of the final byte is significant.
        super::put_nibble(&mut block[4..], i, code);
    }
}
