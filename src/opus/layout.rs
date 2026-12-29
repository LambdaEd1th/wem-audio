use super::{RATE, error};
use crate::{WemError, WemResult};
use rusty_opus::multistream::ChannelLayout;

pub(super) struct Header {
    pub layout: ChannelLayout,
    pub family: u8,
    pub skip: u16,
    pub gain: i16,
    pub mask: u32,
}

/// Speaker positions in interleaved WAV order for the Vorbis layouts.
fn surround_mask(channels: usize) -> u32 {
    match channels {
        3 => 0x007,
        4 => 0x033,
        5 => 0x037,
        6 => 0x03f,
        7 => 0x70f,
        8 => 0x63f,
        _ => 0,
    }
}

impl Header {
    pub fn from_ogg(packet: &[u8]) -> WemResult<Self> {
        // from_opus_head checks the signature, version, size and mapping table.
        let layout = ChannelLayout::from_opus_head(packet).map_err(error)?;
        Ok(Self {
            mask: if packet[18] == 1 {
                surround_mask(layout.nb_channels)
            } else {
                0
            },
            layout,
            family: packet[18],
            skip: u16::from_le_bytes([packet[10], packet[11]]),
            gain: i16::from_le_bytes([packet[16], packet[17]]),
        })
    }

    pub fn wwise(channels: u16, config: u32, family: u8, skip: u16) -> WemResult<Self> {
        let n = usize::from(channels);
        if n > 255 {
            return Err(WemError::unsupported_variant("more than 255 Opus channels"));
        }
        let kind = if config & 255 == u32::from(channels) {
            (config >> 8) & 15
        } else {
            0
        };
        let (layout, family) = match (family, kind) {
            // Wwise stores a channel mask, not the stream counts from OpusHead.
            (1, 1) => {
                let mut layout = ChannelLayout::surround(n, 1).map_err(error)?;
                let coupled = match config >> 12 {
                    0x63f => 3,
                    0x60f | 0x607 | 0x603 => 2,
                    0x007 | 0x003 => 1,
                    _ => 0,
                };
                if coupled * 2 > n {
                    return Err(WemError::invalid_chunk(
                        "fmt ",
                        "Opus speaker mask exceeds channel count",
                    ));
                }
                layout.nb_coupled_streams = coupled;
                layout.nb_streams = n - coupled;
                if n == 7 {
                    layout.mapping = vec![0, 6, 1, 2, 3, 4, 5];
                }
                (layout, 1)
            }
            (255, 1..) => {
                // Non-standard and ambisonic configurations use independent streams.
                let mapping = (0..channels).map(|v| v as u8).collect();
                (ChannelLayout::new(n, n, 0, mapping).map_err(error)?, 255)
            }
            _ if channels <= 2 => (ChannelLayout::surround(n, 0).map_err(error)?, 0),
            _ => return Err(WemError::unsupported_variant("Wwise Opus channel mapping")),
        };
        Ok(Self {
            layout,
            family,
            skip,
            gain: 0,
            mask: if kind == 1 && (config >> 12).count_ones() == u32::from(channels) {
                config >> 12
            } else if family == 1 {
                surround_mask(n)
            } else {
                0
            },
        })
    }

    pub fn switch(channels: u16, skip: u16) -> WemResult<Self> {
        let family = u8::from(channels > 2);
        let layout = ChannelLayout::surround(channels.into(), family.into()).map_err(error)?;
        Ok(Self {
            mask: surround_mask(channels.into()),
            layout,
            family,
            skip,
            gain: 0,
        })
    }

    pub fn to_ogg(&self) -> Vec<u8> {
        let mut out = b"OpusHead".to_vec();
        out.extend_from_slice(&[1, self.layout.nb_channels as u8]);
        out.extend_from_slice(&self.skip.to_le_bytes());
        out.extend_from_slice(&RATE.to_le_bytes());
        out.extend_from_slice(&self.gain.to_le_bytes());
        out.push(self.family);
        if self.family != 0 {
            out.push(self.layout.nb_streams as u8);
            out.push(self.layout.nb_coupled_streams as u8);
            out.extend_from_slice(&self.layout.mapping);
        }
        out
    }

    /// Ogg family 1 uses Vorbis speaker order. WAV uses ascending speaker bits.
    pub fn wav_layout(&self) -> ChannelLayout {
        let mut layout = self.layout.clone();
        if self.family == 1 {
            let order: &[usize] = match layout.nb_channels {
                3 => &[0, 2, 1],
                5 => &[0, 2, 1, 3, 4],
                6 => &[0, 2, 1, 5, 3, 4],
                7 => &[0, 2, 1, 6, 5, 3, 4],
                8 => &[0, 2, 1, 7, 5, 6, 3, 4],
                _ => return layout,
            };
            layout.mapping = order.iter().map(|&i| self.layout.mapping[i]).collect();
        }
        layout
    }
}
