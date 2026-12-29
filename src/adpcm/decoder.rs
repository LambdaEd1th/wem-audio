use super::{AdpcmFormat, ima, platinum};
use crate::{WWISE_FORMAT_IMA_LEGACY, WemCodec, WemError, WemReader, WemResult};
use std::io::{Read, Seek, SeekFrom, Write};

pub(crate) fn decode<R: Read + Seek, W: Write + Seek>(
    reader: WemReader<R>,
    output: W,
) -> WemResult<()> {
    let (mut input, meta, chunks) = reader.into_parts();
    let fmt = chunks.fmt.ok_or_else(|| WemError::missing_chunk("fmt "))?;
    if meta.bits_per_sample != 4 || !meta.block_align.is_multiple_of(meta.channels) {
        return Err(WemError::invalid_chunk(
            "fmt ",
            "invalid 4-bit ADPCM layout",
        ));
    }
    let format = match (meta.codec, meta.block_align / meta.channels) {
        (WemCodec::PtAdpcm, 36) => AdpcmFormat::PtAdpcm,
        (WemCodec::PtAdpcm, 260) => AdpcmFormat::PtAdpcmLarge,
        (WemCodec::ImaAdpcm, 36) if matches!(fmt.size(), 20 | 24 | 40) => AdpcmFormat::Ima,
        _ => return Err(WemError::unsupported_variant("ADPCM block layout")),
    };
    let xbox = meta.format_tag == WWISE_FORMAT_IMA_LEGACY && fmt.size() == 20;
    if xbox && (meta.channels > 2 || !meta.endian.is_little()) {
        return Err(WemError::unsupported_variant("Xbox IMA layout"));
    }

    let frame_size = usize::from(meta.block_align);
    let frame_count = meta.data_size / frame_size as u64;
    // BNK prefetch media can end mid-block. Only decode complete channel groups.
    if (frame_count == 0 && meta.data_size != 0)
        || (!meta.data_size.is_multiple_of(frame_size as u64) && !meta.is_prefetch())
    {
        return Err(WemError::invalid_chunk("data", "incomplete ADPCM frame"));
    }
    let channels = usize::from(meta.channels);
    let samples = format.samples_per_block();
    let mut frame = vec![0; frame_size];
    let mut decoded = vec![0_i16; samples * channels];
    let mut wav = crate::pcm::writer(
        output,
        meta.channels,
        meta.sample_rate,
        frame_count * samples as u64,
    )?;
    input.seek(SeekFrom::Start(meta.data_offset))?;
    for _ in 0..frame_count {
        input.read_exact(&mut frame)?;
        for (ch, out) in decoded.chunks_exact_mut(samples).enumerate() {
            let start = ch * format.block_size();
            let block = &frame[start..start + format.block_size()];
            if xbox && channels == 2 {
                // Old Xbox blocks group the two headers, then alternate 4-byte runs.
                let mut mono = [0; 36];
                for (i, run) in mono.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let offset = i * 8 + ch * 4;
                    run.copy_from_slice(&frame[offset..offset + 4]);
                }
                ima::decode(&mono, out, meta.endian, true);
            } else if format == AdpcmFormat::Ima {
                ima::decode(block, out, meta.endian, xbox);
            } else {
                platinum::decode(block, out)?;
            }
        }
        for i in 0..samples {
            for channel in decoded.chunks_exact(samples) {
                wav.write_sample(channel[i])?;
            }
        }
    }
    wav.finalize()?;
    Ok(())
}
