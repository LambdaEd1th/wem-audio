#![cfg(feature = "wav")]

use std::io::Cursor;
use wwise_wem::{PcmWemEncoder, WemReader};

fn pcm_header(bytes: u32) -> Vec<u8> {
    let mut wav =
        Vec::from(*b"RIFF....WAVEfmt ....\x01\x00\x01\x00........\x02\x00\x10\x00data....");
    for (i, n) in [
        (4, bytes + 36),
        (16, 16),
        (24, 48_000),
        (28, 96_000),
        (40, bytes),
    ] {
        wav[i..i + 4].copy_from_slice(&n.to_le_bytes());
    }
    wav
}

#[test]
fn sizes_large_pcm_in_bytes_without_allocating_the_payload() {
    let header = pcm_header(512 * 1024 * 1024);
    PcmWemEncoder::new(&header[..]).unwrap();
}

#[test]
fn does_not_borrow_pcm_bytes_from_after_the_riff() {
    let mut wav = pcm_header(16);
    wav[4..8].copy_from_slice(&40u32.to_le_bytes());
    wav.resize(60, 0);
    assert!(WemReader::new(Cursor::new(wav)).is_err());
}

#[cfg(feature = "transcode")]
mod playback {
    use super::*;
    use wwise_wem::{WemDecodeOptions, WemResult, decode_wem_to_wav};
    fn decode(bytes: Vec<u8>) -> WemResult<Vec<u8>> {
        let mut output = Vec::new();
        decode_wem_to_wav(
            Cursor::new(bytes),
            Cursor::new(&mut output),
            &WemDecodeOptions::new(),
        )?;
        Ok(output)
    }

    #[test]
    fn preserves_ieee_floats_in_extensible_wave() {
        let mut src = Vec::new();
        let mut writer = hound::WavWriter::new(
            Cursor::new(&mut src),
            hound::WavSpec {
                channels: 1,
                sample_rate: 48_000,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )
        .unwrap();
        for value in [0.25f32, -0.5, 1.0] {
            writer.write_sample(value).unwrap();
        }
        writer.finalize().unwrap();
        let wav = decode(src.clone()).unwrap();
        let samples = hound::WavReader::new(&wav[..])
            .unwrap()
            .into_samples::<f32>()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(samples, [0.25, -0.5, 1.0]);
        src[44] = 0x77;
        assert!(decode(src).is_err());
    }

    #[test]
    fn validates_layout_before_opening_wav_output() {
        for (align, bits) in [(0_u16, 0_u16), (1, 16), (3, 20)] {
            let mut wav = pcm_header(4);
            wav.resize(48, 0);
            wav[32..34].copy_from_slice(&align.to_le_bytes());
            wav[34..36].copy_from_slice(&bits.to_le_bytes());
            assert!(decode(wav).is_err());
        }
    }

    #[test]
    fn preserves_multibuffer_big_endian_pcm24() {
        let mut data = Vec::new();
        for n in -20_000_i32..20_000 {
            data.extend_from_slice(&n.to_be_bytes()[1..]);
        }
        let mut raw =
            Vec::from(*b"RIFX....WAVEfmt ....\x00\x01\x00\x02........\x00\x06\x00\x18data....");
        for (i, n) in [
            (4, data.len() as u32 + 36),
            (16, 16),
            (24, 48000),
            (28, 288000),
            (40, data.len() as u32),
        ] {
            raw[i..i + 4].copy_from_slice(&n.to_be_bytes());
        }
        raw.extend(data);
        let wav = decode(raw).unwrap();
        let reader = hound::WavReader::new(&wav[..]).unwrap();
        assert_eq!(reader.spec().bits_per_sample, 24);
        assert!(
            reader
                .into_samples::<i32>()
                .map(Result::unwrap)
                .eq(-20_000..20_000)
        );
    }
}
