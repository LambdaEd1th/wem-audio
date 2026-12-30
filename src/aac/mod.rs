mod decoder;
mod encoder;

#[cfg(feature = "transcode")]
pub(crate) use decoder::decode_aac_to_wav;
pub use decoder::extract_wem_aac;
#[cfg(not(target_arch = "wasm32"))]
pub use encoder::probe_aac_file;
pub use encoder::{AacMetadata, AacWemEncoder, probe_aac_bytes, probe_aac_metadata};

use crate::{WemError, WemResult};
use symphonia::core::{
    codecs::audio::{AudioCodecParameters, well_known::CODEC_ID_AAC},
    formats::{FormatOptions, FormatReader, Track, probe::Hint},
    io::{MediaSource, MediaSourceStream},
    meta::MetadataOptions,
};

fn open<'a>(
    input: impl MediaSource + 'a,
    extension: Option<&str>,
) -> WemResult<Box<dyn FormatReader + 'a>> {
    let mut hint = Hint::new();
    if let Some(extension) = extension {
        hint.with_extension(extension);
    }
    symphonia::default::get_probe()
        .probe(
            &hint,
            MediaSourceStream::new(Box::new(input), Default::default()),
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| WemError::audio(format!("failed to probe AAC stream: {e}")))
}

fn aac_track(format: &dyn FormatReader) -> WemResult<(&Track, &AudioCodecParameters)> {
    format
        .tracks()
        .iter()
        .find_map(|track| {
            let audio = track.codec_params.as_ref()?.audio()?;
            (audio.codec == CODEC_ID_AAC).then_some((track, audio))
        })
        .ok_or_else(|| WemError::audio("no AAC audio track"))
}

/// Framing of the original AAC payload, independent of its filename.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AacContainer {
    Adts,
    Mp4,
}

impl AacContainer {
    /// Identify a container from its header. Use [probe_aac_metadata] to verify the track.
    pub fn detect(mut data: &[u8]) -> Option<Self> {
        if data.starts_with(b"ID3") {
            let header = data.get(..10)?;
            let mut len = 0usize;
            for &byte in &header[6..10] {
                if byte >= 128 {
                    return None;
                }
                len = (len << 7) | usize::from(byte);
            }
            let footer = if header[3] == 4 && header[5] & 0x10 != 0 {
                10
            } else {
                0
            };
            data = data.get(10 + len + footer..)?;
        }
        if matches!(
            data.get(4..8),
            Some(b"ftyp" | b"moov" | b"mdat" | b"free" | b"wide")
        ) {
            return Some(Self::Mp4);
        }
        let header = data.get(..7)?;
        (header[0] == 0xff && header[1] & 0xf6 == 0xf0 && header[2] & 0x3c != 0x3c)
            .then_some(Self::Adts)
    }
}
