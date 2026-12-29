//! Wwise Opus framing, Ogg Opus remuxing and 48 kHz playback.
mod decoder;
mod encoder;
mod layout;
mod packets;

use crate::{WemError, WemResult};
use rusty_opus::repacketizer::{nb_frames, samples_per_frame};

pub use decoder::OpusWemDecoder;
pub use encoder::{encode_ogg_opus_to_wem, encode_wav_to_opus_wem};

const RATE: u32 = 48_000;
const MAX_SAMPLES: usize = 5_760;

fn error(e: rusty_opus::Error) -> WemError {
    WemError::audio(format!("Opus: {e}"))
}

fn duration(packet: &[u8]) -> WemResult<u32> {
    let frames = nb_frames(packet).map_err(error)?;
    let samples = frames * samples_per_frame(packet[0], RATE as i32);
    if !(1..=MAX_SAMPLES as i32).contains(&samples) {
        return Err(WemError::invalid_chunk(
            "data",
            "invalid Opus packet duration",
        ));
    }
    Ok(samples as u32)
}
