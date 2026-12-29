#[cfg(feature = "transcode")]
mod decoder;
mod encoder;
mod ima;
mod platinum;

#[cfg(feature = "transcode")]
pub(crate) use decoder::decode;
pub use encoder::AdpcmWemEncoder;

/// Wwise ADPCM layout. Each channel owns one block in each interleaved frame.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum AdpcmFormat {
    /// Platinum ADPCM, 64 samples per 36-byte block (PvZ2).
    #[default]
    PtAdpcm,
    /// Platinum ADPCM, 512 samples per 260-byte block.
    PtAdpcmLarge,
    /// Wwise IMA with a predictor and 63 coded samples per 36-byte block.
    Ima,
}

impl AdpcmFormat {
    pub const fn block_size(self) -> usize {
        match self {
            Self::PtAdpcm | Self::Ima => 36,
            Self::PtAdpcmLarge => 260,
        }
    }

    pub const fn samples_per_block(self) -> usize {
        (self.block_size() - 4) * 2
    }
}

fn clamp(sample: i32) -> i16 {
    sample.clamp(i16::MIN as i32, i16::MAX as i32) as i16
}

#[cfg(feature = "transcode")]
fn nibble(bytes: &[u8], index: usize) -> u8 {
    (bytes[index / 2] >> (4 * (index % 2))) & 15
}

fn put_nibble(bytes: &mut [u8], index: usize, value: u8) {
    bytes[index / 2] |= value << (4 * (index % 2));
}
