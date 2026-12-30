mod info;
pub(crate) mod mp4;
mod reader;
#[cfg(any(feature = "opus", feature = "transcode"))]
pub(crate) mod region;
mod types;

pub use info::WemInfo;
#[cfg(feature = "vorbis")]
pub(crate) use reader::read_chunk_exact_from;
pub use reader::{WemReader, inspect_wem, is_ogg_opus};
pub use types::*;

/// AkChannelConfig for conventional speaker layouts, anonymous for other counts.
#[cfg(feature = "wav")]
pub(crate) fn channel_config(channels: u16) -> u32 {
    let mask = match channels {
        1 => 0x004,
        2 => 0x003,
        3 => 0x007,
        4 => 0x603,
        5 => 0x607,
        6 => 0x60f,
        8 => 0x63f,
        _ => return u32::from(channels),
    };
    (mask << 12) | 0x100 | u32::from(channels)
}
