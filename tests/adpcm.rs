#![cfg(feature = "transcode")]

use std::io::Cursor;
use wwise_wem::{
    AdpcmFormat, AdpcmWemEncoder, WemCodec, WemDecodeOptions, WemResult, decode_wem_to_wav,
    inspect_wem,
};

fn encode(format: AdpcmFormat, channels: u16, samples: &[i16]) -> Vec<u8> {
    let mut wav = Vec::new();
    let mut writer = hound::WavWriter::new(
        Cursor::new(&mut wav),
        hound::WavSpec {
            channels,
            sample_rate: 32_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for &sample in samples {
        writer.write_sample(sample).unwrap();
    }
    writer.finalize().unwrap();
    let mut wem = Vec::new();
    AdpcmWemEncoder::with_format(&wav[..], format)
        .unwrap()
        .encode(&mut wem)
        .unwrap();
    wem
}

fn decode(wem: Vec<u8>) -> WemResult<Vec<i16>> {
    let mut wav = Vec::new();
    decode_wem_to_wav(
        Cursor::new(wem),
        Cursor::new(&mut wav),
        &WemDecodeOptions::new(),
    )?;
    Ok(hound::WavReader::new(wav.as_slice())?
        .into_samples::<i16>()
        .collect::<Result<_, _>>()?)
}

#[test]
fn platinum_uses_two_predictors_and_low_nibble_first() {
    let mut wem = encode(AdpcmFormat::PtAdpcm, 1, &[0; 64]);
    let meta = inspect_wem(&mut Cursor::new(&wem)).unwrap();
    assert_eq!(meta.format_tag, 0x8311);
    assert_eq!(meta.codec, WemCodec::PtAdpcm);
    let block = &mut wem[meta.data_offset as usize..];
    block[..7].copy_from_slice(&[100, 0, 102, 0, 0, 0x0f, 0x78]);
    // +14 at scale 0, -56 at scale 2, +8 and -4 at scales 4 and 3.
    assert_eq!(&decode(wem).unwrap()[..6], &[100, 102, 118, 78, 46, 10]);
}

#[test]
fn stereo_adpcm_blocks_are_independent_and_pad_only_the_last_frame() {
    for format in [
        AdpcmFormat::PtAdpcm,
        AdpcmFormat::PtAdpcmLarge,
        AdpcmFormat::Ima,
    ] {
        let n = format.samples_per_block();
        let samples: Vec<i16> = (0..n + 11)
            .flat_map(|i| {
                let amplitude = (7000.0 * (i as f64 * 0.07).sin()) as i16;
                [amplitude, -amplitude]
            })
            .collect();
        let wem = encode(format, 2, &samples);
        let meta = inspect_wem(&mut Cursor::new(&wem)).unwrap();
        assert_eq!(meta.block_align as usize, 2 * format.block_size());
        assert_eq!(
            meta.format_tag,
            if format == AdpcmFormat::Ima {
                2
            } else {
                0x8311
            }
        );
        assert_eq!(meta.data_size as usize, 4 * format.block_size());
        let pcm = decode(wem).unwrap();
        assert_eq!(pcm.len(), n * 4);
        let error: u64 = pcm
            .iter()
            .zip(&samples)
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        assert!(error < samples.len() as u64 * 80, "{format:?}: {error}");
        assert_eq!(decode(encode(format, 1, &[0; 64])).unwrap(), vec![0; n]);
    }
}

#[test]
fn legacy_ima_keeps_final_low_nibble_and_recognizes_both_tags() {
    let mut samples = [0; 64];
    samples[63] = 13;
    let mut wem = encode(AdpcmFormat::Ima, 1, &samples);
    assert_eq!(wem.last(), Some(&7));
    for tag in [2_u16, 0x69] {
        wem[20..22].copy_from_slice(&tag.to_le_bytes());
        let meta = inspect_wem(&mut Cursor::new(&wem)).unwrap();
        assert_eq!(meta.codec, WemCodec::ImaAdpcm);
        assert_eq!(meta.format_tag, tag);
        assert_eq!(decode(wem.clone()).unwrap(), samples);
    }
}

#[test]
fn distinguishes_switch_adpcm_from_ima_and_bounds_partial_frames() {
    let mut wem = encode(AdpcmFormat::PtAdpcmLarge, 1, &[0; 1024]);
    wem[20..22].copy_from_slice(&2_u16.to_le_bytes());
    let meta = inspect_wem(&mut Cursor::new(&wem)).unwrap();
    assert_eq!(meta.codec, WemCodec::PtAdpcm);
    let start = meta.data_offset as usize;
    wem.truncate(start + 269);
    assert_eq!(decode(wem.clone()).unwrap().len(), 512);
    wem[start + 4] = 255;
    assert!(decode(wem.clone()).is_err());
    wem[start + 4] = 0;
    wem[4..8].copy_from_slice(&(44_u32 + 269).to_le_bytes());
    wem[start - 4..start].copy_from_slice(&269_u32.to_le_bytes());
    assert!(decode(wem).is_err());
}

#[test]
fn xbox_ima_uses_alternating_four_byte_runs() {
    let mut wem = encode(AdpcmFormat::Ima, 2, &[0; 128]);
    wem[16..20].copy_from_slice(&20_u32.to_le_bytes());
    wem[20..22].copy_from_slice(&0x69_u16.to_le_bytes());
    wem[36..38].copy_from_slice(&2_u16.to_le_bytes());
    wem.drain(40..44);
    wem[4..8].copy_from_slice(&(40_u32 + 72).to_le_bytes());
    wem[48..56].copy_from_slice(&[100, 0, 0, 0, 200, 0, 0, 0]);
    wem[56] = 7;
    wem[60] = 15;
    assert_eq!(decode(wem).unwrap()[..4], [100, 200, 111, 189]);
}
