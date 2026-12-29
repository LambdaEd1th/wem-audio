use super::{AdpcmFormat, ima, platinum};
use crate::{WWISE_FORMAT_IMA_ADPCM, WWISE_FORMAT_PTADPCM, WemError, WemResult};
use byteorder::{LittleEndian, WriteBytesExt};
use std::io::{Read, Write};

/// Streams 16-bit integer WAV samples into channel-interleaved Wwise ADPCM.
pub struct AdpcmWemEncoder<R: Read> {
    input: hound::WavReader<R>,
    format: AdpcmFormat,
}

impl<R: Read> AdpcmWemEncoder<R> {
    /// Encode PvZ2-style Platinum ADPCM (tag 0x8311).
    pub fn new(input: R) -> WemResult<Self> {
        Self::with_format(input, AdpcmFormat::PtAdpcm)
    }

    pub fn with_format(input: R, format: AdpcmFormat) -> WemResult<Self> {
        let input = hound::WavReader::new(input)?;
        let spec = input.spec();
        if spec.sample_format != hound::SampleFormat::Int || spec.bits_per_sample != 16 {
            return Err(WemError::unsupported_variant(
                "ADPCM requires 16-bit integer WAV",
            ));
        }
        if !(1..=255).contains(&spec.channels) || spec.sample_rate == 0 {
            return Err(WemError::parse(
                "invalid ADPCM channel count or sample rate",
            ));
        }
        Ok(Self { input, format })
    }

    pub fn encode<W: Write>(mut self, mut output: W) -> WemResult<()> {
        let spec = self.input.spec();
        let samples = self.format.samples_per_block();
        let blocks = self.input.duration().div_ceil(samples as u32);
        let frame_size = spec
            .channels
            .checked_mul(self.format.block_size() as u16)
            .ok_or_else(|| WemError::size_overflow("ADPCM block alignment"))?;
        let size = blocks
            .checked_mul(frame_size.into())
            .ok_or_else(|| WemError::size_overflow("ADPCM data"))?;
        let byte_rate =
            u32::try_from(u64::from(spec.sample_rate) * u64::from(frame_size) / samples as u64)
                .map_err(|_| WemError::size_overflow("ADPCM byte rate"))?;
        let tag = match self.format {
            AdpcmFormat::Ima => WWISE_FORMAT_IMA_ADPCM,
            _ => WWISE_FORMAT_PTADPCM,
        };
        output.write_all(b"RIFF")?;
        output.write_u32::<LittleEndian>(
            size.checked_add(44)
                .ok_or_else(|| WemError::size_overflow("RIFF"))?,
        )?;
        output.write_all(b"WAVEfmt ")?;
        output.write_u32::<LittleEndian>(24)?;
        output.write_u16::<LittleEndian>(tag)?;
        output.write_u16::<LittleEndian>(spec.channels)?;
        output.write_u32::<LittleEndian>(spec.sample_rate)?;
        output.write_u32::<LittleEndian>(byte_rate)?;
        output.write_u16::<LittleEndian>(frame_size)?;
        output.write_u16::<LittleEndian>(4)?;
        output.write_u16::<LittleEndian>(6)?;
        output.write_u16::<LittleEndian>(0)?;
        output.write_u32::<LittleEndian>(crate::container::channel_config(spec.channels))?;
        output.write_all(b"data")?;
        output.write_u32::<LittleEndian>(size)?;

        let mut input = self.input.samples::<i16>();
        let mut frame = vec![0_i16; samples * usize::from(spec.channels)];
        let mut block = vec![0; self.format.block_size()];
        for _ in 0..blocks {
            for i in 0..samples {
                for channel in frame.chunks_exact_mut(samples) {
                    channel[i] = input.next().transpose()?.unwrap_or_default();
                }
            }
            for channel in frame.chunks_exact(samples) {
                block.fill(0);
                match self.format {
                    AdpcmFormat::Ima => ima::encode(channel, &mut block),
                    _ => platinum::encode(channel, &mut block),
                }
                output.write_all(&block)?;
            }
        }
        Ok(())
    }
}
