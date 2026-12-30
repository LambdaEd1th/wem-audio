//! Sequential Vorbis audio packets. A single lookahead supplies the next
//! window flag and the page boundary without invalidating a buffered input.

use super::{helpers::ilog, packet::Header};
use crate::{RiffEndian, WemError, WemResult};
use ogg::{PacketWriteEndInfo, PacketWriter};
use std::io::{Read, Write};

pub(super) struct AudioStream<'a> {
    pub header: Header,
    pub endian: RiffEndian,
    pub modified: bool,
    pub modes: &'a [bool],
    pub block_sizes: [u32; 2],
    pub samples: u32,
    pub prefetch: bool,
}

struct AudioPacket {
    payload: Vec<u8>,
    long: bool,
    granule: u64,
}

impl AudioStream<'_> {
    fn next(
        &self,
        input: &mut std::io::Take<impl Read>,
        mask: u8,
    ) -> WemResult<Option<AudioPacket>> {
        if input.limit() == 0 {
            return Ok(None);
        }
        let short = || {
            if self.prefetch {
                Ok(None)
            } else {
                Err(WemError::invalid_chunk("data", "incomplete Vorbis packet"))
            }
        };
        if input.limit() < self.header.len() as u64 {
            return short();
        }
        let packet = self.header.read(input, 0, self.endian)?;
        if packet.size == 0 {
            return Err(WemError::invalid_chunk("data", "empty Vorbis packet"));
        }
        if u64::from(packet.size) > input.limit() {
            return short();
        }
        let size = packet.size as usize;
        let mut payload = Vec::with_capacity(size + usize::from(self.modified));
        payload.resize(size, 0);
        input.read_exact(&mut payload)?;
        let long = if self.modes.is_empty() {
            if self.modified {
                return Err(WemError::parse("missing Vorbis mode flags"));
            }
            false
        } else {
            let mode = (payload[0] >> u8::from(!self.modified)) & mask;
            *self
                .modes
                .get(usize::from(mode))
                .ok_or_else(|| WemError::parse("invalid Vorbis mode number"))?
        };
        let granule = if packet.granule == u32::MAX {
            1
        } else {
            u64::from(packet.granule)
        };
        Ok(Some(AudioPacket {
            payload,
            long,
            granule,
        }))
    }

    pub fn write<W: Write>(
        &self,
        mut input: std::io::Take<impl Read>,
        writer: &mut PacketWriter<'_, W>,
        serial: u32,
    ) -> WemResult<()> {
        let bits = ilog(self.modes.len().saturating_sub(1) as u32);
        let mask = ((1_u16 << bits) - 1) as u8;
        let mut current = self.next(&mut input, mask)?;
        if current.is_none() && self.prefetch {
            return Err(WemError::invalid_chunk(
                "data",
                "no complete Vorbis audio packets",
            ));
        }
        let mut previous = None;
        let mut position = 0_u64;
        while let Some(mut packet) = current {
            let next = self.next(&mut input, mask)?;
            let granule = if self.header == Header::Compact {
                // The first block primes the overlap. Only a complete stream
                // has a final sample count that can trim its last window.
                if let Some(long) = previous {
                    position += u64::from(
                        self.block_sizes[usize::from(long)]
                            + self.block_sizes[usize::from(packet.long)],
                    ) / 4;
                }
                if next.is_none() && !self.prefetch && self.samples > 0 {
                    u64::from(self.samples)
                } else {
                    position
                }
            } else {
                packet.granule
            };
            if self.modified {
                restore(
                    &mut packet.payload,
                    bits,
                    packet.long,
                    previous.unwrap_or(false),
                    next.as_ref().is_some_and(|n| n.long),
                );
            }
            let boundary = match &next {
                None => PacketWriteEndInfo::EndStream,
                // Imported Ogg packets on a page share its last granule.
                Some(p) if self.header != Header::Compact && p.granule == granule => {
                    PacketWriteEndInfo::NormalPacket
                }
                _ => PacketWriteEndInfo::EndPage,
            };
            writer.write_packet(packet.payload, serial, boundary, granule)?;
            previous = Some(packet.long);
            current = next;
        }
        Ok(())
    }
}

/// Restore the omitted audio type bit and, for long modes, two window flags.
/// All remaining bits are shifted together in the same allocation, LSB first.
fn restore(bytes: &mut Vec<u8>, bits: u8, long: bool, previous: bool, next: bool) {
    let shift = if long { 3 } else { 1 };
    let mask = (1_u16 << bits) - 1;
    let first = u16::from(bytes[0]);
    let mut packed = ((first & mask) << 1) | ((first & !mask) << shift);
    if long {
        packed |= (u16::from(previous) << (bits + 1)) | (u16::from(next) << (bits + 2));
    }
    bytes[0] = packed as u8;
    for byte in &mut bytes[1..] {
        packed = (packed >> 8) | (u16::from(*byte) << shift);
        *byte = packed as u8;
    }
    bytes.push((packed >> 8) as u8);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bit_stream::BitWriter;
    use std::io::Cursor;

    #[test]
    fn restores_the_same_bits_as_field_by_field_writing() {
        for bits in 0..=6 {
            for flags in 0..8 {
                let (long, previous, next) = (flags & 1 != 0, flags & 2 != 0, flags & 4 != 0);
                let mut bytes = vec![0xd3, 0xbc, 0x91, 0xff, 0];
                let mut expected = BitWriter::new();
                expected.write_bits(0, 1);
                expected.write_bits(bytes[0].into(), bits);
                if long {
                    expected.write_bits(previous.into(), 1);
                    expected.write_bits(next.into(), 1);
                }
                expected.write_bits((bytes[0] >> bits).into(), 8 - bits);
                for b in &bytes[1..] {
                    expected.write_bits((*b).into(), 8);
                }
                restore(&mut bytes, bits, long, previous, next);
                assert_eq!(bytes, expected.into_inner());
            }
        }
    }

    #[test]
    fn only_prefetch_accepts_an_incomplete_tail_and_uses_block_durations() {
        let mut stream = AudioStream {
            header: Header::Compact,
            endian: RiffEndian::Little,
            modified: true,
            modes: &[false, true],
            block_sizes: [256, 1024],
            samples: 8000,
            prefetch: true,
        };
        for tail in [&[][..], &[3], &[3, 0, 0]] {
            let mut input = vec![1, 0, 0, 1, 0, 1, 1, 0, 1];
            input.extend(tail);
            let emit = |stream: &AudioStream<'_>| {
                let mut bytes = vec![];
                stream.write(
                    input.as_slice().take(input.len() as u64),
                    &mut PacketWriter::new(&mut bytes),
                    1,
                )?;
                Ok::<_, WemError>(bytes)
            };
            let mut ogg = ogg::PacketReader::new(Cursor::new(emit(&stream).unwrap()));
            let mut positions = Vec::new();
            while let Some(packet) = ogg.read_packet().unwrap() {
                positions.push((packet.absgp_page(), packet.last_in_stream()));
            }
            assert_eq!(positions, [(0, false), (320, false), (832, true)]);
            if !tail.is_empty() {
                stream.prefetch = false;
                assert!(emit(&stream).is_err());
                stream.prefetch = true;
            }
        }
    }
}
