use std::io::{self, Read, Seek, SeekFrom};

/// A seekable view of a single payload. Embedded offsets are relative to its start.
pub(crate) struct Region<R> {
    input: R,
    start: u64,
    length: u64,
    pos: u64,
}

impl<R: Seek> Region<R> {
    pub(crate) fn new(mut input: R, start: u64, length: u64) -> io::Result<Self> {
        start
            .checked_add(length)
            .ok_or(io::ErrorKind::InvalidInput)?;
        input.seek(SeekFrom::Start(start))?;
        Ok(Self {
            input,
            start,
            length,
            pos: 0,
        })
    }
}

impl<R: Read> Read for Region<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let limit = (buf.len() as u64).min(self.length - self.pos) as usize;
        let n = self.input.read(&mut buf[..limit])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl<R: Seek> Seek for Region<R> {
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

#[cfg(feature = "transcode")]
impl<R: Read + Seek + Send + Sync> symphonia::core::io::MediaSource for Region<R> {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        Some(self.length)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offsets_are_relative_to_the_payload() {
        let mut view = Region::new(io::Cursor::new(b"pre12345post"), 3, 5).unwrap();
        assert_eq!(view.seek(SeekFrom::End(-2)).unwrap(), 3);
        let mut buf = Vec::new();
        view.read_to_end(&mut buf).unwrap();
        assert_eq!(&buf, b"45");
        assert!(view.seek(SeekFrom::Start(6)).is_err());
        view.rewind().unwrap();
        assert_eq!(view.stream_position().unwrap(), 0);
        assert!(view.seek(SeekFrom::Current(-1)).is_err());
    }
}
