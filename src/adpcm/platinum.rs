// Platinum blocks store two little-endian predictors followed by an adaptive
// scale index. The 16 codes are symmetric around the gap between 7 and 8.
const LEVELS: [i32; 8] = [1, 3, 5, 7, 10, 14, 20, 28];
const INDEX_CHANGE: [i32; 8] = [-1, 0, 0, 0, 1, 1, 2, 2];

#[derive(Clone, Copy)]
struct State {
    prev: i16,
    last: i16,
    index: i32,
}

impl State {
    fn predict(&self) -> i32 {
        2 * i32::from(self.last) - i32::from(self.prev)
    }

    fn advance(&mut self, code: u8) -> i16 {
        let magnitude = usize::from(if code < 8 { 7 - code } else { code - 8 });
        let step = (LEVELS[magnitude] << self.index) >> 1;
        let value = self.predict() + if code < 8 { -step } else { step };
        self.prev = self.last;
        self.last = super::clamp(value);
        self.index = (self.index + INDEX_CHANGE[magnitude]).clamp(0, 11);
        self.last
    }

    fn quantize(&mut self, sample: i16) -> u8 {
        let residual = i32::from(sample) - self.predict();
        let distance = residual.abs();
        // Choose the nearest scaled level. At index zero the half-steps
        // round down, giving the distinct levels 0, 1, 2, 3, 5, 7, 10, 14.
        let magnitude = if self.index == 0 {
            [0, 1, 2, 4, 6, 8, 12].partition_point(|&edge| distance > edge)
        } else {
            // Compare against midpoints before rounding the residual to avoid
            // systematically undershooting at larger scales.
            [4, 8, 12, 17, 24, 34, 48].partition_point(|&sum| 4 * distance > (sum << self.index))
        } as u8;
        let code = if residual < 0 {
            7 - magnitude
        } else {
            8 + magnitude
        };
        self.advance(code);
        code
    }
}

#[cfg(feature = "transcode")]
pub(super) fn decode(block: &[u8], out: &mut [i16]) -> crate::WemResult<()> {
    if block[4] > 11 {
        return Err(crate::WemError::invalid_field(
            "PTADPCM scale",
            u64::from(block[4]),
            "expected 0..=11",
        ));
    }
    let mut state = State {
        prev: i16::from_le_bytes([block[0], block[1]]),
        last: i16::from_le_bytes([block[2], block[3]]),
        index: i32::from(block[4]),
    };
    out[0] = state.prev;
    out[1] = state.last;
    for (i, sample) in out[2..].iter_mut().enumerate() {
        *sample = state.advance(super::nibble(&block[5..], i));
    }
    Ok(())
}

pub(super) fn encode(samples: &[i16], block: &mut [u8]) {
    let mut state = State {
        prev: samples[0],
        last: samples[1],
        index: 0,
    };
    // Estimate the initial scale from the first few reconstructed samples.
    // This lets each independent block follow both silence and sharp attacks.
    state.index = (0..=11)
        .min_by_key(|&index| {
            let mut trial = State { index, ..state };
            samples[2..10]
                .iter()
                .map(|&sample| {
                    trial.quantize(sample);
                    i64::from(trial.last.abs_diff(sample)).pow(2)
                })
                .sum::<i64>()
        })
        .unwrap_or(0);
    block[..2].copy_from_slice(&state.prev.to_le_bytes());
    block[2..4].copy_from_slice(&state.last.to_le_bytes());
    block[4] = state.index as u8;
    for (i, &sample) in samples[2..].iter().enumerate() {
        super::put_nibble(&mut block[5..], i, state.quantize(sample));
    }
}
