use crate::{WemCodec, WemError, WemReader, WemResult};
use std::io::{Read, Seek, SeekFrom, Write};

pub(crate) fn process_pcm<R: Read + Seek, W: Write + Seek>(
    reader: WemReader<R>,
    output: W,
) -> WemResult<()> {
    let meta = reader.metadata();
    let bits = meta.bits_per_sample;
    let float = meta.codec == WemCodec::FloatPcm;
    if !matches!(bits, 8 | 16 | 24 | 32) || (float && bits != 32) {
        return Err(WemError::unsupported_variant("PCM bit depth"));
    }
    let width = bits / 8;
    let frame = meta
        .channels
        .checked_mul(width)
        .ok_or_else(|| WemError::size_overflow("PCM block alignment"))?;
    if frame != meta.block_align {
        return Err(WemError::invalid_chunk(
            "fmt ",
            "inconsistent PCM block alignment",
        ));
    }
    let trailing = meta.data_size % u64::from(frame);
    if trailing != 0 && (!meta.is_prefetch() || meta.data_size < u64::from(frame)) {
        return Err(WemError::invalid_chunk("data", "incomplete PCM frame"));
    }
    let mut remaining = meta.data_size - trailing;
    if meta.sample_rate.checked_mul(frame.into()).is_none() || remaining > u64::from(u32::MAX - 68)
    {
        return Err(WemError::size_overflow("PCM WAV"));
    }
    let spec = hound::WavSpec {
        channels: meta.channels,
        sample_rate: meta.sample_rate,
        bits_per_sample: bits,
        sample_format: if float {
            hound::SampleFormat::Float
        } else {
            hound::SampleFormat::Int
        },
    };
    let endian = meta.endian;
    let offset = meta.data_offset;
    let mut input = reader.into_inner();
    input.seek(SeekFrom::Start(offset))?;
    let mut wav = hound::WavWriter::new(output, spec)?;
    // Keep whole interleaved frames together across reads, including 24-bit samples.
    let frame = usize::from(frame);
    let mut buffer = vec![0; (32 * 1024 / frame).max(1) * frame];
    while remaining > 0 {
        let n = remaining.min(buffer.len() as u64) as usize;
        let chunk = &mut buffer[..n];
        input.read_exact(chunk)?;
        if !endian.is_little() && width > 1 {
            for bytes in chunk.chunks_exact_mut(width.into()) {
                bytes.reverse();
            }
        }
        match bits {
            8 => {
                for &byte in chunk.iter() {
                    wav.write_sample((byte ^ 128) as i8)?;
                }
            }
            16 => {
                for &bytes in chunk.as_chunks::<2>().0 {
                    wav.write_sample(i16::from_le_bytes(bytes))?;
                }
            }
            24 => {
                for &[a, b, c] in chunk.as_chunks::<3>().0 {
                    wav.write_sample(i32::from_le_bytes([0, a, b, c]) >> 8)?;
                }
            }
            _ if float => {
                for &bytes in chunk.as_chunks::<4>().0 {
                    wav.write_sample(f32::from_le_bytes(bytes))?;
                }
            }
            _ => {
                for &bytes in chunk.as_chunks::<4>().0 {
                    wav.write_sample(i32::from_le_bytes(bytes))?;
                }
            }
        }
        remaining -= n as u64;
    }
    wav.finalize()?;
    Ok(())
}
