//! Pure Rust readers, writers, and converters for Audiokinetic Wwise WEM audio.
//!
//! Inspect WEM metadata, convert Vorbis and Opus streams to and from Ogg,
//! encode PCM, PTADPCM, Wwise IMA and Opus from WAV, wrap AAC, or decode to WAV.

pub mod container;
pub mod error;

#[cfg(feature = "aac")]
mod aac;
#[cfg(feature = "wav")]
mod adpcm;
#[cfg(feature = "vorbis")]
mod bit_stream;
#[cfg(feature = "opus")]
mod opus;
#[cfg(feature = "wav")]
mod pcm;
#[cfg(feature = "transcode")]
mod transcode;
#[cfg(feature = "vorbis")]
mod vorbis;

pub use container::*;
pub use error::{WemError, WemResult};
#[cfg(feature = "vorbis")]
pub use vorbis::{
    CodebookLibrary, PacketFormat, SetupFormat, VorbisOptions, VorbisWemDecoder, VorbisWemEncoder,
};

#[cfg(all(feature = "aac", not(target_arch = "wasm32")))]
pub use aac::probe_aac_file;
#[cfg(feature = "aac")]
pub use aac::{
    AacContainer, AacMetadata, AacWemEncoder, extract_wem_aac, probe_aac_bytes, probe_aac_metadata,
};
#[cfg(feature = "wav")]
pub use adpcm::{AdpcmFormat, AdpcmWemEncoder};
#[cfg(feature = "opus")]
pub use opus::{OpusWemDecoder, encode_ogg_opus_to_wem, encode_wav_to_opus_wem};
#[cfg(feature = "wav")]
pub use pcm::PcmWemEncoder;
#[cfg(feature = "transcode")]
pub use transcode::{WemDecodeOptions, decode_wem_to_wav};
