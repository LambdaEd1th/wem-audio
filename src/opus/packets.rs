use super::{duration, layout::Header};
use crate::{WemCodec, WemError, WemReader, WemResult};
use byteorder::{BigEndian, LittleEndian, ReadBytesExt};
use ogg::PacketReader;
use std::io::{self, Read, Seek, SeekFrom, Write};

/// An Ogg reader must stop at the end of the WEM data chunk.
struct Region<'a, R> {
    input: &'a mut R,
    start: u64,
    length: u64,
    pos: u64,
}

impl<R: Read> Read for Region<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let limit = (buf.len() as u64).min(self.length - self.pos) as usize;
        let n = self.input.read(&mut buf[..limit])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl<R: Seek> Seek for Region<'_, R> {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let pos = match from {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::Current(n) => self.pos.checked_add_signed(n),
            SeekFrom::End(n) => self.length.checked_add_signed(n),
        }
        .filter(|&p| p <= self.length)
        .ok_or(io::ErrorKind::InvalidInput)?;
        self.input.seek(SeekFrom::Start(self.start + pos))?;
        self.pos = pos;
        Ok(pos)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Ogg {
    pub start: u64,
    pub length: u64,
    pub prefetch: bool,
}

impl Ogg {
    pub fn copy<R: Read + Seek, W: Write>(&self, input: &mut R, mut output: W) -> WemResult<()> {
        input.seek(SeekFrom::Start(self.start))?;
        let size = io::copy(&mut input.take(self.length), &mut output)?;
        if size != self.length {
            return Err(WemError::invalid_chunk("data", "short Ogg Opus stream"));
        }
        Ok(())
    }

    /// Validate the logical stream and return its length on the 48 kHz clock.
    pub fn walk<R: Read + Seek>(
        &self,
        input: &mut R,
        mut visit: impl FnMut(Vec<u8>, u64) -> WemResult<()>,
    ) -> WemResult<(Header, u64)> {
        input.seek(SeekFrom::Start(self.start))?;
        let mut reader = PacketReader::new(Region {
            input,
            start: self.start,
            length: self.length,
            pos: 0,
        });
        let err = |e: ogg::OggReadError| WemError::ogg(e.to_string());
        let head = reader.read_packet_expected().map_err(err)?;
        let header = Header::from_ogg(&head.data)?;
        let serial = head.stream_serial();
        let tags = reader.read_packet_expected().map_err(err)?;
        if !head.first_in_stream()
            || tags.stream_serial() != serial
            || !tags.data.starts_with(b"OpusTags")
        {
            return Err(WemError::ogg("missing OpusTags or mismatched stream"));
        }
        let mut total = 0_u64;
        let mut origin = None;
        let mut end = None;
        loop {
            let packet = match reader.read_packet() {
                Ok(Some(p)) => p,
                Ok(None) => break,
                Err(ogg::OggReadError::ReadError(e))
                    if self.prefetch && e.kind() == io::ErrorKind::UnexpectedEof =>
                {
                    break;
                }
                Err(e) => return Err(err(e)),
            };
            if packet.stream_serial() != serial || end.is_some() {
                return Err(WemError::unsupported_variant("multiple Ogg Opus streams"));
            }
            total += u64::from(duration(&packet.data)?);
            if packet.last_in_page() {
                // A cropped Ogg stream can have a nonzero granule origin.
                let base = *origin.get_or_insert_with(|| packet.absgp_page().saturating_sub(total));
                if packet.last_in_stream() {
                    end = packet
                        .absgp_page()
                        .checked_sub(base)
                        .filter(|&n| n <= total);
                    if end.is_none() {
                        return Err(WemError::ogg("invalid final Opus granule"));
                    }
                }
            }
            visit(packet.data, total)?;
        }
        let end = match end {
            Some(end) => end,
            None if self.prefetch => total,
            None => return Err(WemError::ogg("missing Opus end of stream")),
        };
        if end <= u64::from(header.skip) {
            return Err(WemError::ogg("no playable Opus samples"));
        }
        Ok((header, end))
    }
}

/// A packet index keeps compressed payloads in the caller's seekable source.
pub(super) struct Raw {
    start: u64,
    sizes: Vec<u16>,
    switch: bool,
}

impl Raw {
    pub fn read<R: Read + Seek>(
        reader: &mut WemReader<R>,
    ) -> WemResult<(Self, Header, Option<u64>)> {
        let meta = reader.metadata().clone();
        let fmt = reader
            .chunks()
            .fmt
            .ok_or_else(|| WemError::missing_chunk("fmt "))?;
        let switch = meta.codec == WemCodec::OpusNx;
        let mut extra = [0u8; 20];
        let len = if switch { 20 } else { 16 };
        reader.read_chunk_exact(fmt, 20, &mut extra[..len])?;
        let field = |i: usize| {
            meta.endian
                .read_u32([extra[i], extra[i + 1], extra[i + 2], extra[i + 3]])
        };
        let count = field(4);
        let mut start = meta.data_offset;
        let mut left = meta.data_size;
        let mut sizes = Vec::new();
        let header = if switch {
            let seek = u64::from(field(16));
            left = left
                .checked_sub(seek)
                .ok_or_else(|| WemError::invalid_chunk("data", "invalid Switch seek size"))?;
            start += seek;
            let mut skip = 0;
            while left >= 8 {
                let input = reader.input_mut();
                let offset = meta.data_offset + meta.data_size - left;
                input.seek(SeekFrom::Start(offset))?;
                let size = u16::try_from(input.read_u32::<BigEndian>()?)
                    .map_err(|_| WemError::size_overflow("Switch Opus packet"))?;
                if size == 0 {
                    return Err(WemError::invalid_chunk("data", "empty Switch Opus packet"));
                }
                if u64::from(size) + 8 > left {
                    break;
                }
                if sizes.is_empty() {
                    input.seek(SeekFrom::Current(4))?;
                    let mut prefix = [0; 2];
                    let n = usize::from(size).min(2);
                    input.read_exact(&mut prefix[..n])?;
                    skip = (duration(&prefix[..n])? / 8) as u16;
                }
                sizes.push(size);
                left -= 8 + u64::from(size);
            }
            Header::switch(meta.channels, skip)?
        } else {
            if extra[14] != 1 || meta.bits_per_sample != 0 || meta.block_align != 0 {
                return Err(WemError::unsupported_variant(
                    "Wwise Opus version or framing",
                ));
            }
            let skip = meta.endian.read_u16([extra[12], extra[13]]);
            let header = Header::wwise(meta.channels, field(0), extra[15], skip)?;
            let seek = reader
                .chunks()
                .seek
                .ok_or_else(|| WemError::missing_chunk("seek"))?;
            let packets = field(8);
            if seek.size() != u64::from(packets) * 2 || seek.is_truncated() {
                return Err(WemError::invalid_chunk(
                    "seek",
                    "Opus packet count mismatch",
                ));
            }
            let input = reader.input_mut();
            input.seek(SeekFrom::Start(seek.offset()))?;
            for _ in 0..packets {
                let size = input.read_u16::<LittleEndian>()?;
                if size == 0 {
                    return Err(WemError::invalid_chunk("seek", "empty Opus packet"));
                }
                if u64::from(size) > left {
                    if meta.is_prefetch() {
                        break;
                    }
                    return Err(WemError::invalid_chunk("seek", "Opus packet exceeds data"));
                }
                sizes.push(size);
                left -= u64::from(size);
            }
            header
        };
        if sizes.is_empty() || (left != 0 && !meta.is_prefetch()) {
            return Err(WemError::invalid_chunk(
                "data",
                "invalid Opus packet boundaries",
            ));
        }
        // NX stores the original sample count at the original sample rate.
        let end = (count != 0 && (!switch || meta.sample_rate == super::RATE))
            .then_some(u64::from(count) + u64::from(header.skip));
        Ok((
            Self {
                start,
                sizes,
                switch,
            },
            header,
            end,
        ))
    }

    pub fn walk<R: Read + Seek>(
        &self,
        input: &mut R,
        end: Option<u64>,
        mut visit: impl FnMut(Vec<u8>, u64, bool) -> WemResult<()>,
    ) -> WemResult<()> {
        input.seek(SeekFrom::Start(self.start))?;
        let mut total = 0_u64;
        for (i, &size) in self.sizes.iter().enumerate() {
            if self.switch {
                input.seek(SeekFrom::Current(8))?;
            }
            let mut packet = vec![0; usize::from(size)];
            input.read_exact(&mut packet)?;
            total += u64::from(duration(&packet)?);
            let last = i + 1 == self.sizes.len() || end.is_some_and(|n| total >= n);
            visit(packet, end.map_or(total, |n| total.min(n)), last)?;
            if last {
                break;
            }
        }
        Ok(())
    }
}
