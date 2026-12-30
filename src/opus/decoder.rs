use super::{
    MAX_SAMPLES, RATE, error,
    layout::Header,
    packets::{Ogg, Raw},
};
use crate::{WemCodec, WemError, WemReader, WemResult};
use ogg::{PacketWriteEndInfo, PacketWriter};
use rusty_opus::multistream::OpusMSDecoder;
use std::io::{Read, Seek, SeekFrom, Write};

enum Source {
    Embedded(Ogg),
    Raw(Raw),
}

/// Read Switch, embedded Ogg and seek-table Wwise Opus without a native decoder.
pub struct OpusWemDecoder<R> {
    input: R,
    header: Header,
    source: Source,
    end: Option<u64>,
}

impl<R: Read + Seek> OpusWemDecoder<R> {
    pub fn new(input: R) -> WemResult<Self> {
        Self::from_reader(WemReader::new(input)?)
    }

    /// Open a standalone Ogg Opus stream for the same PCM playback path.
    pub fn from_ogg(mut input: R) -> WemResult<Self> {
        let length = input.seek(SeekFrom::End(0))?;
        Self::embedded(
            input,
            Ogg {
                start: 0,
                length,
                prefetch: false,
            },
        )
    }

    fn embedded(mut input: R, ogg: Ogg) -> WemResult<Self> {
        let (header, end) = ogg.walk(&mut input, |_, _| Ok(()))?;
        Ok(Self {
            input,
            header,
            source: Source::Embedded(ogg),
            end: Some(end),
        })
    }

    pub fn from_reader(mut reader: WemReader<R>) -> WemResult<Self> {
        let meta = reader.metadata().clone();
        match meta.codec {
            WemCodec::Opus | WemCodec::OpusNx => {
                let (packets, header, end) = Raw::read(&mut reader)?;
                Ok(Self {
                    input: reader.into_inner(),
                    header,
                    source: Source::Raw(packets),
                    end,
                })
            }
            WemCodec::OpusOgg => {
                if meta.format_tag == crate::WWISE_FORMAT_OPUS_OGG
                    && (meta.bits_per_sample != 0 || meta.block_align != 0)
                {
                    return Err(WemError::unsupported_variant("Ogg Opus WEM framing"));
                }
                let mut prefix = 0;
                if let Some(chunk) = reader.chunks().meta {
                    let mut bytes = [0; 4];
                    reader.read_chunk_exact(chunk, 4, &mut bytes)?;
                    prefix = u64::from(meta.endian.read_u32(bytes));
                }
                let length = meta.data_size.checked_sub(prefix).ok_or_else(|| {
                    WemError::invalid_chunk("meta", "Opus prefix exceeds payload")
                })?;
                let result = Self::embedded(
                    reader.into_inner(),
                    Ogg {
                        start: meta.data_offset + prefix,
                        length,
                        prefetch: meta.is_prefetch(),
                    },
                )?;
                if result.channels() != meta.channels {
                    return Err(WemError::invalid_chunk(
                        "fmt ",
                        "Opus channel count mismatch",
                    ));
                }
                Ok(result)
            }
            _ => Err(WemError::UnsupportedCodec {
                format_tag: meta.format_tag,
            }),
        }
    }

    pub fn channels(&self) -> u16 {
        self.header.layout.nb_channels as u16
    }

    /// Copy embedded Ogg or repacketize Wwise frames without recompressing.
    pub fn decode_to_ogg<W: Write>(mut self, output: W) -> WemResult<()> {
        if let Source::Embedded(ogg) = &self.source
            && !ogg.prefetch
        {
            return ogg.copy(&mut self.input, output);
        }
        let mut writer = PacketWriter::new(output);
        let serial = u32::from_le_bytes(*b"WEMO");
        writer.write_packet(self.header.to_ogg(), serial, PacketWriteEndInfo::EndPage, 0)?;
        let vendor = env!("CARGO_PKG_NAME").as_bytes();
        let mut tags = Vec::with_capacity(16 + vendor.len());
        tags.extend_from_slice(b"OpusTags");
        tags.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
        tags.extend_from_slice(vendor);
        tags.extend_from_slice(&0_u32.to_le_bytes()); // no user comments
        writer.write_packet(tags, serial, PacketWriteEndInfo::EndPage, 0)?;
        let skip = u64::from(self.header.skip);
        let mut write = |packet, granule, last| {
            if last && granule <= skip {
                return Err(WemError::parse("Opus pre-skip exceeds stream"));
            }
            let mode = if last {
                PacketWriteEndInfo::EndStream
            } else {
                PacketWriteEndInfo::NormalPacket
            };
            writer.write_packet(packet, serial, mode, granule)?;
            Ok(())
        };
        match self.source {
            Source::Raw(raw) => raw.walk(&mut self.input, self.end, |packet, pos, last| {
                write(std::mem::take(packet), pos, last)
            }),
            Source::Embedded(ogg) => {
                let end = self.end.unwrap_or(0);
                let mut finished = false;
                ogg.walk(&mut self.input, |packet, granule| {
                    if finished {
                        return Ok(());
                    }
                    finished = granule >= end;
                    write(packet, granule.min(end), finished)
                })?;
                Ok(())
            }
        }
    }

    /// Decode interleaved PCM16 at the native Opus clock, applying gain and trim.
    pub fn decode_to_wav<W: Write + Seek>(mut self, mut output: W) -> WemResult<()> {
        let channels = self.channels();
        let skip = u64::from(self.header.skip);
        let mut wav = crate::pcm::writer(
            &mut output,
            channels,
            RATE,
            self.end.unwrap_or_default().saturating_sub(skip),
        )?;
        let mut decoder =
            OpusMSDecoder::with_layout(RATE as i32, self.header.wav_layout()).map_err(error)?;
        let gain = 32768.0 * 10_f32.powf(f32::from(self.header.gain) / (20.0 * 256.0));
        let channels = usize::from(channels);
        let mut pcm = vec![0.; channels * MAX_SAMPLES];
        let mut position = 0_u64;
        let end = self.end.unwrap_or(u64::MAX);
        let mut decode = |packet: &[u8]| -> WemResult<()> {
            if position >= end {
                return Ok(());
            }
            let n = decoder
                .decode(packet, MAX_SAMPLES, &mut pcm)
                .map_err(error)?;
            let start = skip.saturating_sub(position).min(n as u64) as usize;
            let stop = (end - position).min(n as u64) as usize;
            position += n as u64;
            if position.saturating_sub(skip) > u64::from(u32::MAX - 68) / (2 * channels as u64) {
                return Err(WemError::size_overflow("decoded Opus WAV"));
            }
            for &sample in &pcm[start * channels..stop * channels] {
                wav.write_sample((sample * gain).round() as i16)?;
            }
            Ok(())
        };
        match self.source {
            Source::Embedded(ogg) => {
                ogg.walk(&mut self.input, |packet, _| decode(&packet))?;
            }
            Source::Raw(raw) => {
                raw.walk(&mut self.input, self.end, |packet, _, _| decode(packet))?
            }
        }
        if position <= skip {
            return Err(WemError::parse("Opus pre-skip exceeds stream"));
        }
        wav.finalize()?;
        if channels > 2 {
            // hound emits WAVEFORMATEXTENSIBLE with the first N bits set.
            // Replace dwChannelMask to match the actual decoded speaker order.
            output.seek(SeekFrom::Start(40))?;
            output.write_all(&self.header.mask.to_le_bytes())?;
            output.seek(SeekFrom::End(0))?;
        }
        Ok(())
    }
}
