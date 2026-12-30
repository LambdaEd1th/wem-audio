use crate::container::{WemCodec, WemReader};
use crate::error::{WemError, WemResult};
use std::io::{Read, Seek, Write};

pub fn extract_wem_aac<R: Read + Seek, W: Write>(input: R, output: W) -> WemResult<()> {
    WemReader::new(input)?.extract_aac(output)
}

impl<R: Read + Seek> WemReader<R> {
    /// Copy the available original AAC payload without demuxing or decoding.
    pub fn extract_aac(&mut self, output: impl Write) -> WemResult<()> {
        let reader = self;
        if reader.metadata().codec != WemCodec::Aac {
            return Err(WemError::UnsupportedCodec {
                format_tag: reader.metadata().codec.format_tag(),
            });
        }
        let data = reader
            .chunks()
            .data
            .ok_or_else(|| WemError::missing_chunk("data"))?;
        reader.copy_chunk_to(data, output)?;
        Ok(())
    }
}

#[cfg(feature = "transcode")]
pub(crate) fn decode_aac_to_wav<R: Read + Seek + Send + Sync, W: Write + Seek>(
    mut reader: WemReader<R>,
    output: W,
) -> WemResult<()> {
    use crate::container::{mp4::audio_span, region::Region};
    use symphonia::core::codecs::audio::AudioDecoderOptions;

    let meta = reader.metadata().clone();
    let timing = audio_span(reader.input_mut(), &meta);
    let payload = Region::new(reader.into_inner(), meta.data_offset, meta.data_size)?;
    // A BNK prefix can end inside mdat. In streaming mode the demuxer
    // consumes the available complete packets instead of seeking past them.
    let mut format = if meta.is_prefetch() {
        super::open(
            symphonia::core::io::ReadOnlySource::new(payload),
            Some("m4a"),
        )?
    } else {
        super::open(payload, Some("m4a"))?
    };
    let (track, track_audio) = super::aac_track(&*format)?;
    let track_id = track.id;
    let channels = meta.channels;
    let sample_rate = meta.sample_rate;

    let channels_count = track_audio
        .channels
        .as_ref()
        .map(|channels| {
            u16::try_from(channels.count())
                .map_err(|_| WemError::parse("AAC channel count exceeds u16"))
        })
        .transpose()?
        .unwrap_or(channels);
    let sample_rate_val = track_audio.sample_rate.unwrap_or(sample_rate);
    if channels_count == 0 {
        return Err(WemError::parse("AAC channel count is unavailable"));
    }
    if sample_rate_val == 0 {
        return Err(WemError::parse("AAC sample rate is unavailable"));
    }

    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(track_audio, &AudioDecoderOptions::default())
        .map_err(|error| WemError::parse(format!("Symphonia codec error: {error}")))?;

    // MP4 edits are not applied by this demuxer. Use the container range
    // only if it describes the current track and the backend has no trims.
    let mut trim = timing.filter(|span| {
        track.num_frames == Some(span.total)
            && sample_rate == sample_rate_val
            && track.delay.unwrap_or(0) == 0
            && track.padding.unwrap_or(0) == 0
    });
    let mut wav_writer = crate::pcm::writer(output, channels_count, sample_rate_val, 0)?;
    let mut position = 0_u64;
    let mut written = 0_u64;
    let channels = usize::from(channels_count);
    let mut samples = Vec::<i16>::new();
    loop {
        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            Err(symphonia::core::errors::Error::IoError(error))
                if meta.is_prefetch() && error.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(error) => {
                return Err(WemError::parse(format!("AAC packet read error: {error}")));
            }
        };

        if packet.track_id != track_id {
            continue;
        }

        let decoded = match decoder.decode(&packet) {
            Ok(decoded) => decoded,
            Err(symphonia::core::errors::Error::IoError(error))
                if meta.is_prefetch() && error.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(error) => return Err(WemError::parse(format!("AAC decode error: {error}"))),
        };
        if position == 0 && (packet.trim_start.get() != 0 || packet.trim_end.get() != 0) {
            trim = None;
        }
        decoded.copy_to_vec_interleaved(&mut samples);
        if !samples.len().is_multiple_of(channels) {
            return Err(WemError::parse("incomplete AAC frame"));
        }
        let n = (samples.len() / channels) as u64;
        let (start, stop) = match trim {
            Some(t) => (
                t.start.saturating_sub(position).min(n),
                (t.start + t.frames).saturating_sub(position).min(n),
            ),
            None => (0, n),
        };
        position += n;
        written += stop - start;
        if written > u64::from(u32::MAX - 68) / (2 * channels as u64) {
            return Err(WemError::size_overflow("decoded AAC WAV"));
        }
        for &sample in &samples[start as usize * channels..stop as usize * channels] {
            wav_writer.write_sample(sample)?;
        }
    }
    if written == 0 || (!meta.is_prefetch() && trim.is_some_and(|span| written != span.frames)) {
        return Err(WemError::invalid_chunk("data", "incomplete AAC stream"));
    }
    wav_writer.finalize()?;
    Ok(())
}
