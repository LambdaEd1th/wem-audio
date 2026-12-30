use crate::container::{WemCodec, WemReader};
use crate::error::{WemError, WemResult};
use crate::{CodebookLibrary, VorbisOptions, VorbisWemDecoder};
#[cfg(target_arch = "wasm32")]
use std::io::Cursor;
#[cfg(not(target_arch = "wasm32"))]
use std::io::SeekFrom;
use std::io::{BufReader, Read, Seek, Write};
use symphonia::core::codecs::audio::{AudioDecoderOptions, well_known::CODEC_ID_VORBIS};
use symphonia::core::formats::FormatOptions;
use symphonia::core::formats::probe::Hint;
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;

/// Options for the high-level WEM-to-WAV decoder.
#[derive(Clone)]
pub struct WemDecodeOptions {
    vorbis_codebooks: Option<CodebookLibrary>,
}

impl Default for WemDecodeOptions {
    fn default() -> Self {
        Self {
            vorbis_codebooks: Some(CodebookLibrary::standard()),
        }
    }
}

impl WemDecodeOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_vorbis_codebooks(mut self, codebooks: CodebookLibrary) -> Self {
        self.vorbis_codebooks = Some(codebooks);
        self
    }

    pub fn without_vorbis_codebooks(mut self) -> Self {
        self.vorbis_codebooks = None;
        self
    }
}

/// Decodes WEM to WAV. PCM retains its sample format and other codecs produce PCM16.
pub fn decode_wem_to_wav<R, W>(input: R, output: W, options: &WemDecodeOptions) -> WemResult<()>
where
    R: Read + Seek + Send + Sync,
    W: Write + Seek,
{
    WemReader::new(BufReader::new(input))?.decode_to_wav(output, options)
}

impl<R: Read + Seek + Send + Sync> WemReader<R> {
    /// Decode an already inspected source, reusing its chunk table.
    pub fn decode_to_wav(
        self,
        output: impl Write + Seek,
        options: &WemDecodeOptions,
    ) -> WemResult<()> {
        let reader = self;
        match reader.metadata().codec {
            WemCodec::Vorbis => {
                let mut vorbis_options = VorbisOptions::new().without_codebooks();
                if let Some(codebooks) = &options.vorbis_codebooks {
                    vorbis_options = vorbis_options.with_codebooks(codebooks.clone());
                }
                let mut decoder = VorbisWemDecoder::from_reader(reader, vorbis_options)?;

                #[cfg(not(target_arch = "wasm32"))]
                {
                    let mut ogg = tempfile::tempfile()?;
                    {
                        let mut stream = std::io::BufWriter::new(&mut ogg);
                        decoder.decode_to_ogg(&mut stream)?;
                        stream.flush()?;
                    }
                    ogg.seek(SeekFrom::Start(0))?;
                    decode_ogg_to_wav(ogg, output)
                }
                #[cfg(target_arch = "wasm32")]
                {
                    let mut ogg = Vec::new();
                    decoder.decode_to_ogg(&mut ogg)?;
                    decode_ogg_to_wav(Cursor::new(ogg), output)
                }
            }
            WemCodec::ImaAdpcm | WemCodec::PtAdpcm => crate::adpcm::decode(reader, output),
            WemCodec::Opus | WemCodec::OpusNx | WemCodec::OpusOgg => {
                crate::OpusWemDecoder::from_reader(reader)?.decode_to_wav(output)
            }
            WemCodec::Aac => crate::aac::decode_aac_to_wav(reader, output),
            WemCodec::Pcm | WemCodec::ExtensiblePcm | WemCodec::FloatPcm => {
                crate::pcm::process_pcm(reader, output)
            }
            WemCodec::Unknown(format_tag) => Err(WemError::UnsupportedCodec { format_tag }),
        }
    }
}

fn decode_ogg_to_wav<S, W>(input: S, output: W) -> WemResult<()>
where
    S: MediaSource,
    W: Write + Seek,
{
    let media = MediaSourceStream::new(Box::new(input), Default::default());
    let mut hint = Hint::new();
    hint.with_extension("ogg");
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            media,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|error| WemError::audio(format!("Vorbis probe failed: {error}")))?;
    let track = format
        .tracks()
        .iter()
        .find(|track| {
            track
                .codec_params
                .as_ref()
                .and_then(|params| params.audio())
                .is_some_and(|audio| audio.codec == CODEC_ID_VORBIS)
        })
        .ok_or_else(|| WemError::audio("Ogg stream has no Vorbis track"))?;
    let audio_params = track
        .codec_params
        .as_ref()
        .and_then(|params| params.audio())
        .ok_or_else(|| WemError::audio("Vorbis audio parameters are unavailable"))?;
    let channels = u16::try_from(
        audio_params
            .channels
            .as_ref()
            .map(|channels| channels.count())
            .filter(|channels| *channels > 0)
            .ok_or_else(|| WemError::audio("Vorbis channel count is unavailable"))?,
    )
    .map_err(|_| WemError::size_overflow("Vorbis channel count"))?;
    let sample_rate = audio_params
        .sample_rate
        .filter(|sample_rate| *sample_rate > 0)
        .ok_or_else(|| WemError::audio("Vorbis sample rate is unavailable"))?;
    let track_id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(audio_params, &AudioDecoderOptions::default())
        .map_err(|error| WemError::audio(format!("Vorbis decoder failed: {error}")))?;
    let mut wav = crate::pcm::writer(output, channels, sample_rate, 0)?;
    let mut samples = Vec::<i16>::new();
    let mut written = 0_u64;
    loop {
        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            Err(symphonia::core::errors::Error::IoError(error))
                if error.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(error) => {
                return Err(WemError::audio(format!(
                    "Vorbis packet read failed: {error}"
                )));
            }
        };
        if packet.track_id != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(decoded) => decoded,
            Err(symphonia::core::errors::Error::IoError(error))
                if error.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(error) => {
                return Err(WemError::audio(format!("Vorbis decode failed: {error}")));
            }
        };
        decoded.copy_to_vec_interleaved(&mut samples);
        written += samples.len() as u64;
        if written > u64::from(u32::MAX - 68) / 2 {
            return Err(WemError::size_overflow("decoded Vorbis WAV"));
        }
        for &sample in &samples {
            wav.write_sample(sample)?;
        }
    }
    wav.finalize()?;
    Ok(())
}
