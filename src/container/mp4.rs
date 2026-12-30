//! Read only the timing boxes needed for WEM inspection and gapless AAC playback.
//! Leave track demux, codec selection and all compressed packets to Symphonia.

use super::WemMetadata;
use std::io::{Read, Seek, SeekFrom};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AudioSpan {
    pub start: u64,
    pub frames: u64,
    pub total: u64,
}

#[derive(Clone, Copy)]
struct Atom {
    start: u64,
    end: u64,
}

impl Atom {
    fn bytes<const N: usize>(
        self,
        input: &mut (impl Read + Seek),
        relative: u64,
    ) -> Option<[u8; N]> {
        let pos = self.start.checked_add(relative)?;
        if pos.checked_add(N as u64)? > self.end {
            return None;
        }
        let mut out = [0; N];
        input.seek(SeekFrom::Start(pos)).ok()?;
        input.read_exact(&mut out).ok()?;
        Some(out)
    }

    fn word(self, input: &mut (impl Read + Seek), offset: u64) -> Option<u32> {
        self.bytes(input, offset).map(u32::from_be_bytes)
    }

    fn next(&mut self, input: &mut (impl Read + Seek), tag: &[u8; 4]) -> Option<Self> {
        while self.start < self.end {
            let head = self.bytes::<8>(input, 0)?;
            let (size, header) = match u32::from_be_bytes(head[..4].try_into().ok()?) {
                0 => (self.end - self.start, 8),
                1 => (u64::from_be_bytes(self.bytes(input, 8)?), 16),
                size => (u64::from(size), 8),
            };
            if size < header || size > self.end - self.start {
                return None;
            }
            let atom = Self {
                start: self.start + header,
                end: self.start + size,
            };
            self.start = atom.end;
            if &head[4..] == tag {
                return Some(atom);
            }
        }
        None
    }

    fn child(mut self, input: &mut (impl Read + Seek), tag: &[u8; 4]) -> Option<Self> {
        self.next(input, tag)
    }

    // mvhd and mdhd have the same version-dependent time fields.
    fn clock(self, input: &mut (impl Read + Seek)) -> Option<(u32, u64)> {
        match self.bytes::<1>(input, 0)?[0] {
            0 => Some((self.word(input, 12)?, self.word(input, 16)?.into())),
            1 => Some((
                self.word(input, 20)?,
                u64::from_be_bytes(self.bytes(input, 24)?),
            )),
            _ => None,
        }
    }
}

/// Only trust iTunSMPB if the three lengths account for the entire media timeline.
fn gapless(input: &mut (impl Read + Seek), moov: Atom, total: u64) -> Option<AudioSpan> {
    let mut meta = moov.child(input, b"udta")?.child(input, b"meta")?;
    meta.start = meta.start.checked_add(4)?; // full box version and flags
    let mut tags = meta.child(input, b"ilst")?;
    while let Some(item) = tags.next(input, b"----") {
        if !item.child(input, b"mean").is_some_and(|a| {
            a.end - a.start == 20 && a.bytes(input, 4) == Some(*b"com.apple.iTunes")
        }) || !item
            .child(input, b"name")
            .is_some_and(|a| a.end - a.start == 12 && a.bytes(input, 4) == Some(*b"iTunSMPB"))
        {
            continue;
        }
        let data = item.child(input, b"data")?;
        if data.word(input, 0)? != 1 {
            return None;
        }
        // The first four fields are 8, 8, 8 and 16 hex digits plus separators.
        let text = data.bytes::<44>(input, 8)?;
        let mut fields = std::str::from_utf8(&text).ok()?.split_ascii_whitespace();
        let mut field = |width| {
            let word = fields.next()?;
            (word.len() == width)
                .then(|| u64::from_str_radix(word, 16).ok())
                .flatten()
        };
        field(8)?;
        let start = field(8)?;
        let tail = field(8)?;
        let frames = field(16)?;
        if frames > 0 && start.checked_add(frames)?.checked_add(tail)? == total {
            return Some(AudioSpan {
                start,
                frames,
                total,
            });
        }
    }
    None
}

fn edit(
    input: &mut (impl Read + Seek),
    moov: Atom,
    trak: Atom,
    rate: u32,
    total: u64,
) -> Option<AudioSpan> {
    let list = trak.child(input, b"edts")?.child(input, b"elst")?;
    if list.word(input, 4)? != 1 {
        return None;
    }
    let (ticks, start, rate_offset) = match list.bytes::<1>(input, 0)?[0] {
        0 => (
            u64::from(list.word(input, 8)?),
            u64::from(list.word(input, 12)?),
            16,
        ),
        1 => (
            u64::from_be_bytes(list.bytes(input, 8)?),
            u64::from_be_bytes(list.bytes(input, 16)?),
            24,
        ),
        _ => return None,
    };
    // Only single, forward, normal-speed edits map to a contiguous frame range.
    if list.word(input, rate_offset)? != 0x10000 || start >= total {
        return None;
    }
    let scale = u64::from(moov.child(input, b"mvhd")?.clock(input)?.0);
    let frames = ticks
        .checked_mul(rate.into())?
        .checked_add(scale / 2)?
        .checked_div(scale)?
        .min(total - start);
    (frames > 0).then_some(AudioSpan {
        start,
        frames,
        total,
    })
}

pub(crate) fn audio_span(input: &mut (impl Read + Seek), meta: &WemMetadata) -> Option<AudioSpan> {
    let root = Atom {
        start: meta.data_offset,
        end: meta.data_offset.checked_add(meta.data_size)?,
    };
    let moov = root.child(input, b"moov")?;
    let mut tracks = moov;
    let mut audio = None;
    while let Some(trak) = tracks.next(input, b"trak") {
        let mdia = trak.child(input, b"mdia")?;
        if mdia.child(input, b"hdlr")?.bytes::<4>(input, 8)? != *b"soun" {
            continue;
        }
        // A movie-wide tag is ambiguous for multiple audio tracks.
        if audio.is_some() {
            return None;
        }
        let (rate, total) = mdia.child(input, b"mdhd")?.clock(input)?;
        if rate != meta.sample_rate || matches!(total, 0 | u64::MAX) || total == u64::from(u32::MAX)
        {
            return None;
        }
        audio = Some((trak, rate, total));
    }
    let (trak, rate, total) = audio?;
    gapless(input, moov, total).or_else(|| edit(input, moov, trak, rate, total))
}
