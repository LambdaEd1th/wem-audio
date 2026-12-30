//! Packet framing for Wwise Vorbis headers and audio.
use crate::{RiffEndian, WemError, WemResult};
use std::io::{Read, Seek, SeekFrom};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Header {
    /// u16 size, inferred granule
    Compact,
    /// u16 size, u32 granule
    Standard,
    /// u32 size, u32 granule
    Legacy,
}

pub(super) struct Packet {
    pub offset: u64,
    pub size: u32,
    pub granule: u32,
    pub next_offset: u64,
}

impl Header {
    pub fn len(self) -> usize {
        match self {
            Self::Compact => 2,
            Self::Standard => 6,
            Self::Legacy => 8,
        }
    }
    pub fn at(
        self,
        stream: &mut (impl Read + Seek),
        offset: u64,
        endian: RiffEndian,
    ) -> WemResult<Packet> {
        stream.seek(SeekFrom::Start(offset))?;
        self.read(stream, offset, endian)
    }

    /// Read at the current position, leaving the cursor on the payload.
    pub fn read(
        self,
        stream: &mut impl Read,
        offset: u64,
        endian: RiffEndian,
    ) -> WemResult<Packet> {
        let mut buf = [0; 8];
        stream.read_exact(&mut buf[..self.len()])?;
        let size = match self {
            Self::Legacy => endian.read_u32(buf[..4].try_into().unwrap()),
            _ => u32::from(endian.read_u16([buf[0], buf[1]])),
        };
        let granule = match self {
            Self::Legacy => endian.read_u32(buf[4..8].try_into().unwrap()),
            Self::Standard => endian.read_u32(buf[2..6].try_into().unwrap()),
            Self::Compact => 0,
        };
        let offset = offset
            .checked_add(self.len() as u64)
            .ok_or_else(|| WemError::size_overflow("Vorbis packet header"))?;
        let next_offset = offset
            .checked_add(u64::from(size))
            .ok_or_else(|| WemError::size_overflow("Vorbis packet end"))?;
        Ok(Packet {
            offset,
            size,
            granule,
            next_offset,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn test_packet_no_granule_little_endian() {
        // 2-byte header: size = 0x0102 = 258
        let data = vec![0x02, 0x01];
        let mut cursor = Cursor::new(data);

        let packet = Header::Compact
            .at(&mut cursor, 0, RiffEndian::Little)
            .unwrap();

        assert_eq!(Header::Compact.len(), 2);
        assert_eq!(packet.offset, 2);
        assert_eq!(packet.size, 258);
        assert_eq!(packet.granule, 0);
        assert_eq!(packet.next_offset, 2 + 258);
    }

    #[test]
    fn test_packet_no_granule_big_endian() {
        // 2-byte header: size = 0x0102 = 258
        let data = vec![0x01, 0x02];
        let mut cursor = Cursor::new(data);

        let packet = Header::Compact.at(&mut cursor, 0, RiffEndian::Big).unwrap();

        assert_eq!(Header::Compact.len(), 2);
        assert_eq!(packet.size, 258);
        assert_eq!(packet.granule, 0);
    }

    #[test]
    fn test_packet_with_granule_little_endian() {
        // 6-byte header: size = 0x0100 = 256, granule = 0x04030201
        let data = vec![0x00, 0x01, 0x01, 0x02, 0x03, 0x04];
        let mut cursor = Cursor::new(data);

        let packet = Header::Standard
            .at(&mut cursor, 0, RiffEndian::Little)
            .unwrap();

        assert_eq!(Header::Standard.len(), 6);
        assert_eq!(packet.offset, 6);
        assert_eq!(packet.size, 256);
        assert_eq!(packet.granule, 0x04030201);
        assert_eq!(packet.next_offset, 6 + 256);
    }

    #[test]
    fn test_packet_with_granule_big_endian() {
        // 6-byte header: size = 0x0100 = 256, granule = 0x01020304
        let data = vec![0x01, 0x00, 0x01, 0x02, 0x03, 0x04];
        let mut cursor = Cursor::new(data);

        let packet = Header::Standard
            .at(&mut cursor, 0, RiffEndian::Big)
            .unwrap();

        assert_eq!(Header::Standard.len(), 6);
        assert_eq!(packet.size, 256);
        assert_eq!(packet.granule, 0x01020304);
    }

    #[test]
    fn test_packet_at_offset() {
        // Put packet header at offset 10
        let mut data = vec![0u8; 16];
        data[10] = 0x80; // size low byte
        data[11] = 0x00; // size high byte = 128

        let mut cursor = Cursor::new(data);
        let packet = Header::Compact
            .at(&mut cursor, 10, RiffEndian::Little)
            .unwrap();

        assert_eq!(packet.offset, 12); // 10 + 2
        assert_eq!(packet.size, 128);
        assert_eq!(packet.next_offset, 12 + 128);
    }

    #[test]
    fn test_packet8_little_endian() {
        // 8-byte header: size = 0x00000100 = 256, granule = 0x12345678
        let data = vec![0x00, 0x01, 0x00, 0x00, 0x78, 0x56, 0x34, 0x12];
        let mut cursor = Cursor::new(data);

        let packet = Header::Legacy
            .at(&mut cursor, 0, RiffEndian::Little)
            .unwrap();

        assert_eq!(Header::Legacy.len(), 8);
        assert_eq!(packet.offset, 8);
        assert_eq!(packet.size, 256);
        assert_eq!(packet.granule, 0x12345678);
        assert_eq!(packet.next_offset, 8 + 256);
    }

    #[test]
    fn test_packet8_big_endian() {
        // 8-byte header: size = 0x00000100 = 256, granule = 0x12345678
        let data = vec![0x00, 0x00, 0x01, 0x00, 0x12, 0x34, 0x56, 0x78];
        let mut cursor = Cursor::new(data);

        let packet = Header::Legacy.at(&mut cursor, 0, RiffEndian::Big).unwrap();

        assert_eq!(Header::Legacy.len(), 8);
        assert_eq!(packet.size, 256);
        assert_eq!(packet.granule, 0x12345678);
    }

    #[test]
    fn test_packet8_at_offset() {
        // Put packet header at offset 20
        let mut data = vec![0u8; 30];
        data[20] = 0x40; // size bytes (little-endian)
        data[21] = 0x00;
        data[22] = 0x00;
        data[23] = 0x00; // size = 64
        data[24] = 0x00; // granule bytes
        data[25] = 0x10;
        data[26] = 0x00;
        data[27] = 0x00; // granule = 4096

        let mut cursor = Cursor::new(data);
        let packet = Header::Legacy
            .at(&mut cursor, 20, RiffEndian::Little)
            .unwrap();

        assert_eq!(packet.offset, 28); // 20 + 8
        assert_eq!(packet.size, 64);
        assert_eq!(packet.granule, 4096);
        assert_eq!(packet.next_offset, 28 + 64);
    }

    #[test]
    fn test_packet_read_error_on_short_data() {
        let data = vec![0x00]; // Only 1 byte, need at least 2
        let mut cursor = Cursor::new(data);

        let result = Header::Compact.at(&mut cursor, 0, RiffEndian::Little);
        assert!(result.is_err());
    }

    #[test]
    fn test_packet8_read_error_on_short_data() {
        let data = vec![0x00; 4]; // Only 4 bytes, need 8
        let mut cursor = Cursor::new(data);

        let result = Header::Legacy.at(&mut cursor, 0, RiffEndian::Little);
        assert!(result.is_err());
    }
}
