//! Lightweight WEM timing and sampler metadata. Available without codec features.

use super::{WemChunk, WemCodec, WemMetadata, WemReader, mp4};
use std::{
    io::{Cursor, Read, Seek},
    ops::Range,
};

impl WemMetadata {
    /// Rate of the decoded frames. Switch headers can carry an original rate.
    pub const fn playback_rate(&self) -> u32 {
        if self.codec.is_opus() {
            48_000
        } else {
            self.sample_rate
        }
    }

    // NX counts use the original sample clock. Wwise and Ogg Opus counts are 48 kHz.
    pub(crate) fn playback_frames(&self, count: u64) -> u64 {
        if self.codec == WemCodec::OpusNx {
            let rate = u64::from(self.sample_rate);
            (count * 48_000 + rate / 2) / rate
        } else {
            count
        }
    }

    /// True when the complete, nonempty declared data lies within this RIFF.
    pub fn is_complete(&self) -> bool {
        !self.is_prefetch()
            && self.data_size != 0
            && self
                .data_offset
                .checked_add(self.data_size)
                .is_some_and(|end| end <= self.declared_riff_size)
    }
}

/// Container metadata. Sample counts refer to the declared full stream, even
/// when the bank only stores the first packets. No codec is initialized.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WemInfo {
    pub header: WemMetadata,
    /// Full stream length in frames at [Self::sample_rate], when known.
    pub samples: Option<u64>,
    /// First valid sampler loop, in frames. End is exclusive.
    pub loop_range: Option<Range<u64>>,
}

impl WemInfo {
    pub fn inspect(bytes: &[u8]) -> Option<Self> {
        Some(WemReader::new(Cursor::new(bytes)).ok()?.info())
    }

    pub fn sample_rate(&self) -> u32 {
        self.header.playback_rate()
    }

    /// Full duration rounded to milliseconds. With no sample count this
    /// is an estimate based on the container's average byte rate.
    pub fn duration_ms(&self) -> Option<u64> {
        let (units, rate) = match self.samples {
            Some(n) => (n, u64::from(self.sample_rate())),
            None => (
                u64::from(self.header.declared_data_size),
                u64::from(self.header.average_bytes_per_second),
            ),
        };
        (units.checked_mul(1000)?.checked_add(rate / 2)?).checked_div(rate)
    }

    pub fn is_complete(&self) -> bool {
        self.header.is_complete()
    }
}

impl<R: Read + Seek> WemReader<R> {
    /// Inspect timing without decoding packets or initializing a decoder.
    /// Invalid optional metadata is omitted.
    pub fn info(&mut self) -> WemInfo {
        let header = self.metadata().clone();
        let chunks = self.chunks().clone();
        let aac = if header.codec == WemCodec::Aac {
            mp4::audio_span(self.input_mut(), &header).map(|s| s.frames)
        } else {
            None
        };
        let mut field = |chunk: WemChunk, offset| {
            let mut buf = [0; 4];
            self.read_chunk_exact(chunk, offset, &mut buf).ok()?;
            Some(u64::from(header.endian.read_u32(buf)))
        };
        let size = u64::from(header.declared_data_size);
        let block = u64::from(header.block_align);
        let samples = match header.codec {
            WemCodec::Aac => aac,
            WemCodec::Pcm | WemCodec::ExtensiblePcm | WemCodec::FloatPcm => size.checked_div(block),
            WemCodec::ImaAdpcm | WemCodec::PtAdpcm => {
                let channels = u64::from(header.channels);
                match block / channels {
                    n @ (36 | 260) if block.is_multiple_of(channels) => {
                        Some(size / block * ((n - 4) * 2))
                    }
                    _ => None,
                }
            }
            WemCodec::Vorbis => match chunks.vorb {
                Some(vorb) => field(vorb, 0),
                None => chunks
                    .fmt
                    .filter(|fmt| fmt.size() == 0x42)
                    .and_then(|fmt| field(fmt, 0x18)),
            },
            codec if codec.is_opus() && header.format_tag != super::WAVE_FORMAT_EXTENSIBLE => {
                chunks
                    .fmt
                    .and_then(|fmt| field(fmt, 0x18))
                    .map(|n| header.playback_frames(n))
            }
            _ => None,
        }
        .filter(|&n| n > 0);
        let loop_range = chunks.smpl.and_then(|chunk| {
            if field(chunk, 0x1c)? == 0 {
                return None;
            }
            let start = header.playback_frames(field(chunk, 0x2c)?);
            let end = match field(chunk, 0x30)? {
                0 => samples?,
                last => header.playback_frames(last + 1),
            };
            (start < end && samples.is_none_or(|count| end <= count)).then_some(start..end)
        });
        WemInfo {
            header,
            samples,
            loop_range,
        }
    }
}
