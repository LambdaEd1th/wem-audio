use super::{RATE, error, packets::Ogg};
use crate::{
    WWISE_FORMAT_OPUS, WWISE_FORMAT_OPUS_OGG, WemError, WemResult, container::channel_config,
};
use byteorder::{LittleEndian, WriteBytesExt};
use rusty_opus::{Application, OpusEncoder};
use std::io::{Read, Seek, SeekFrom, Write};

const FRAME: usize = 960;
const SKIP: u16 = 120; // 2.5 ms CELT overlap with RestrictedLowDelay.

struct Format {
    channels: u16,
    samples: u32,
    size: u32,
    packets: Option<u32>,
    skip: u16,
}

impl Format {
    fn write(&self, mut out: impl Write) -> WemResult<()> {
        let extra = match self.packets {
            Some(n) => n
                .checked_mul(2)
                .and_then(|v| v.checked_add(8))
                .ok_or_else(|| WemError::size_overflow("Opus seek table"))?,
            None => 0,
        };
        let riff = self
            .size
            .checked_add(56)
            .and_then(|v| v.checked_add(extra))
            .ok_or_else(|| WemError::size_overflow("Opus WEM"))?;
        let avg = u32::try_from(u64::from(self.size) * u64::from(RATE) / u64::from(self.samples))
            .map_err(|_| WemError::size_overflow("Opus byte rate"))?;
        out.write_all(b"RIFF")?;
        out.write_u32::<LittleEndian>(riff)?;
        out.write_all(b"WAVEfmt ")?;
        out.write_u32::<LittleEndian>(36)?;
        out.write_u16::<LittleEndian>(if self.packets.is_some() {
            WWISE_FORMAT_OPUS
        } else {
            WWISE_FORMAT_OPUS_OGG
        })?;
        out.write_u16::<LittleEndian>(self.channels)?;
        out.write_u32::<LittleEndian>(RATE)?;
        out.write_u32::<LittleEndian>(avg)?;
        out.write_u32::<LittleEndian>(0)?; // block align, bits per sample
        out.write_u16::<LittleEndian>(if self.packets.is_some() { 16 } else { 18 })?;
        out.write_u16::<LittleEndian>(if self.packets.is_some() {
            FRAME as u16
        } else {
            0
        })?;
        out.write_u32::<LittleEndian>(channel_config(self.channels))?;
        out.write_u32::<LittleEndian>(self.samples)?;
        if let Some(count) = self.packets {
            out.write_u32::<LittleEndian>(count)?;
            out.write_u16::<LittleEndian>(self.skip)?;
            out.write_all(&[1, 0])?; // version, implicit mono/stereo mapping
            out.write_all(b"seek")?;
            out.write_u32::<LittleEndian>(count * 2)?;
        } else {
            out.write_u32::<LittleEndian>(self.size)?;
            out.write_u32::<LittleEndian>(self.samples + u32::from(self.skip))?;
        }
        Ok(())
    }
}

/// Wrap an Ogg Opus stream in a 0x3040 WEM. Packets, tags and gain are preserved.
pub fn encode_ogg_opus_to_wem<R: Read + Seek, W: Write>(
    mut input: R,
    mut output: W,
) -> WemResult<()> {
    let length = input.seek(SeekFrom::End(0))?;
    let size = u32::try_from(length).map_err(|_| WemError::size_overflow("Ogg Opus input"))?;
    let ogg = Ogg {
        start: 0,
        length,
        prefetch: false,
    };
    let (header, end) = ogg.walk(&mut input, |_, _| Ok(()))?;
    let samples = u32::try_from(end).map_err(|_| WemError::size_overflow("Ogg Opus granule"))?
        - u32::from(header.skip);
    Format {
        channels: header.layout.nb_channels as u16,
        samples,
        size,
        packets: None,
        skip: header.skip,
    }
    .write(&mut output)?;
    output.write_all(b"data")?;
    output.write_u32::<LittleEndian>(size)?;
    ogg.copy(&mut input, output)
}

/// Encode mono or stereo 16-bit WAV to a 0x3041 WEM. The seek table is
/// backpatched so long streams need only one PCM frame and two bytes per packet.
pub fn encode_wav_to_opus_wem<R: Read, W: Write + Seek>(input: R, mut output: W) -> WemResult<()> {
    let mut wav = hound::WavReader::new(input)?;
    let spec = wav.spec();
    if spec.sample_format != hound::SampleFormat::Int
        || spec.bits_per_sample != 16
        || !(1..=2).contains(&spec.channels)
    {
        return Err(WemError::unsupported_variant(
            "Opus encoding requires mono or stereo PCM16 WAV",
        ));
    }
    if !(1000..=384000).contains(&spec.sample_rate) || wav.duration() == 0 {
        return Err(WemError::unsupported_variant(
            "empty WAV or unsupported sample rate",
        ));
    }
    let samples = u32::try_from(
        (u64::from(wav.duration()) * u64::from(RATE)).div_ceil(u64::from(spec.sample_rate)),
    )
    .map_err(|_| WemError::size_overflow("Opus sample count"))?;
    let count = samples
        .checked_add(u32::from(SKIP))
        .ok_or_else(|| WemError::size_overflow("Opus samples"))?
        .div_ceil(FRAME as u32);
    let mut fmt = Format {
        channels: spec.channels,
        samples,
        size: 0,
        packets: Some(count),
        skip: SKIP,
    };
    let start = output.stream_position()?;
    fmt.write(&mut output)?;
    let mut sizes = vec![0; count as usize * 2];
    output.write_all(&sizes)?;
    output.write_all(b"data")?;
    output.write_u32::<LittleEndian>(0)?;
    let channels = usize::from(spec.channels);
    let mut encoder =
        OpusEncoder::new(RATE as i32, channels, Application::RestrictedLowDelay).map_err(error)?;
    encoder.bitrate_bps = if channels == 1 { 80_000 } else { 128_000 };
    let mut pcm = vec![0.; FRAME * channels];
    let mut packet = [0u8; 1500];
    let mut source = Input::new(spec)?;
    let mut iter = wav.samples::<i16>();
    for size in sizes.as_chunks_mut::<2>().0 {
        source.fill(&mut iter, &mut pcm)?;
        let len = encoder.encode(&pcm, FRAME, &mut packet).map_err(error)?;
        size.copy_from_slice(&(len as u16).to_le_bytes());
        fmt.size = fmt
            .size
            .checked_add(len as u32)
            .ok_or_else(|| WemError::size_overflow("Opus data"))?;
        output.write_all(&packet[..len])?;
    }
    let end = output.stream_position()?;
    output.seek(SeekFrom::Start(start))?;
    fmt.write(&mut output)?;
    output.write_all(&sizes)?;
    output.write_all(b"data")?;
    output.write_u32::<LittleEndian>(fmt.size)?;
    output.seek(SeekFrom::Start(end))?;
    Ok(())
}

struct Input {
    resamplers: Vec<speexdsp_resampler::State>,
    planes: Vec<Vec<f32>>,
    position: usize,
}

impl Input {
    fn new(spec: hound::WavSpec) -> WemResult<Self> {
        let channels = usize::from(spec.channels);
        let n = spec.sample_rate.div_ceil(50) as usize;
        // Keep filter histories isolated even when the two inputs are
        // resampled in separate calls into a shared scratch buffer.
        let mut resamplers = Vec::new();
        if spec.sample_rate != RATE {
            for _ in 0..channels {
                let mut state =
                    speexdsp_resampler::State::new(1, spec.sample_rate as usize, RATE as usize, 5)
                        .map_err(|_| WemError::audio("cannot resample WAV for Opus"))?;
                state.skip_zeros();
                resamplers.push(state);
            }
        }
        Ok(Self {
            resamplers,
            planes: vec![vec![0.; n]; channels],
            position: n,
        })
    }

    fn fill(
        &mut self,
        input: &mut impl Iterator<Item = Result<i16, hound::Error>>,
        out: &mut [f32],
    ) -> WemResult<()> {
        let mut next = || {
            input
                .next()
                .transpose()
                .map(|s| f32::from(s.unwrap_or_default()) / 32768.0)
        };
        if self.resamplers.is_empty() {
            for sample in out {
                *sample = next()?;
            }
            return Ok(());
        }
        let channels = self.planes.len();
        let mut written = 0;
        let mut buffer = [0.; FRAME];
        while written < FRAME {
            if self.position == self.planes[0].len() {
                for i in 0..self.position {
                    for plane in &mut self.planes {
                        plane[i] = next()?;
                    }
                }
                self.position = 0;
            }
            let mut step = None;
            for (ch, plane) in self.planes.iter().enumerate() {
                let result = self.resamplers[ch]
                    .process_float(0, &plane[self.position..], &mut buffer[..FRAME - written])
                    .map_err(|_| WemError::audio("WAV resampling failed"))?;
                if result == (0, 0) || step.replace(result).is_some_and(|other| other != result) {
                    return Err(WemError::audio("inconsistent resampling position"));
                }
                for (i, &sample) in buffer[..result.1].iter().enumerate() {
                    out[(written + i) * channels + ch] = sample;
                }
            }
            let (used, produced) = step.ok_or_else(|| WemError::audio("no WAV channels"))?;
            self.position += used;
            written += produced;
        }
        Ok(())
    }
}
