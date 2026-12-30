#![cfg(feature = "opus")]

use std::io::Cursor;
use wwise_wem::{
    OpusWemDecoder, WemCodec, WemReader, encode_ogg_opus_to_wem, encode_wav_to_opus_wem,
};

fn pcm(rate: u32, channels: u16, frames: usize) -> Vec<u8> {
    let mut output = Vec::new();
    let mut wav = hound::WavWriter::new(
        Cursor::new(&mut output),
        hound::WavSpec {
            sample_rate: rate,
            channels,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for i in 0..frames {
        for ch in 0..channels {
            wav.write_sample(signal(i, rate, ch)).unwrap();
        }
    }
    wav.finalize().unwrap();
    output
}

fn signal(i: usize, rate: u32, ch: u16) -> i16 {
    let freq = 390.0 + 237.0 * f64::from(ch);
    (12000.0 * (i as f64 * freq * std::f64::consts::TAU / f64::from(rate)).sin()) as i16
}

fn to_wav(wem: &[u8]) -> Vec<i16> {
    let mut output = vec![];
    let reader = OpusWemDecoder::new(Cursor::new(wem)).unwrap();
    let channels = reader.channels();
    reader.decode_to_wav(Cursor::new(&mut output)).unwrap();
    let wav = hound::WavReader::new(&output[..]).unwrap();
    assert_eq!(wav.spec().sample_rate, 48000);
    assert_eq!(wav.spec().channels, channels);
    wav.into_samples().collect::<Result<_, _>>().unwrap()
}

#[test]
fn opus_encodes_resampled_mono_and_stereo_with_exact_trim() {
    for (rate, channels) in [
        (48000, 1),
        (48000, 2),
        (44100, 2),
        (32000, 1),
        (22050, 2),
        (96000, 2),
    ] {
        let n = rate as usize / 10 + 75;
        let mut out = vec![];
        encode_wav_to_opus_wem(&pcm(rate, channels, n)[..], Cursor::new(&mut out)).unwrap();
        let reader = WemReader::new(Cursor::new(&out)).unwrap();
        assert_eq!(reader.metadata().codec, WemCodec::Opus);
        assert!(!reader.metadata().is_prefetch());
        assert!(reader.chunks().seek.is_some());
        let samples = to_wav(&out);
        let n_out = (n * 48000).div_ceil(rate as usize);
        assert_eq!(samples.len(), n_out * channels as usize);
        for ch in 0..channels {
            let error: u64 = (400..n_out - 400)
                .map(|i| {
                    let value = samples[i * channels as usize + ch as usize];
                    u64::from(value.abs_diff(signal(i, 48000, ch)))
                })
                .sum();
            assert!(
                error / ((n_out - 800) as u64) < 2000,
                "{rate} Hz channel {ch}, total error {error}"
            );
        }
    }
}

#[test]
fn opus_rewrap_preserves_ogg_bytes_and_does_not_reencode_packets() {
    let mut raw = vec![];
    encode_wav_to_opus_wem(&pcm(48000, 1, 3891)[..], Cursor::new(&mut raw)).unwrap();
    let mut ogg = vec![];
    OpusWemDecoder::new(Cursor::new(&raw))
        .unwrap()
        .decode_to_ogg(&mut ogg)
        .unwrap();
    let mut packets = ogg::PacketReader::new(Cursor::new(&ogg));
    packets.read_packet_expected().unwrap(); // OpusHead
    let tags = packets.read_packet_expected().unwrap().data;
    assert_eq!(&tags[..8], b"OpusTags");
    let len = u32::from_le_bytes(tags[8..12].try_into().unwrap()) as usize;
    assert_eq!(&tags[12..12 + len], env!("CARGO_PKG_NAME").as_bytes());
    assert_eq!(&tags[12 + len..], &[0; 4]);

    let mut embedded = vec![];
    encode_ogg_opus_to_wem(Cursor::new(&ogg), &mut embedded).unwrap();
    assert_eq!(
        WemReader::new(Cursor::new(&embedded))
            .unwrap()
            .metadata()
            .codec,
        WemCodec::OpusOgg
    );
    let mut restored = vec![];
    OpusWemDecoder::new(Cursor::new(&embedded))
        .unwrap()
        .decode_to_ogg(&mut restored)
        .unwrap();
    assert_eq!(ogg, restored);
    assert_eq!(to_wav(&raw), to_wav(&embedded));
}

fn chunk(out: &mut Vec<u8>, tag: &[u8], bytes: &[u8]) {
    out.extend(tag);
    out.extend((bytes.len() as u32).to_le_bytes());
    out.extend(bytes);
}

fn wem(fmt: &[u8], seek: &[u8], data: &[u8]) -> Vec<u8> {
    let mut wave = b"WAVE".to_vec();
    chunk(&mut wave, b"fmt ", fmt);
    if !seek.is_empty() {
        chunk(&mut wave, b"seek", seek);
    }
    chunk(&mut wave, b"data", data);
    let mut wem = vec![];
    chunk(&mut wem, b"RIFF", &wave);
    wem
}

fn fmt(tag: u16, channels: u16, len: usize) -> Vec<u8> {
    let mut fmt = vec![0; len];
    fmt[..2].copy_from_slice(&tag.to_le_bytes());
    fmt[2..4].copy_from_slice(&channels.to_le_bytes());
    fmt[4..8].copy_from_slice(&48000_u32.to_le_bytes());
    fmt[16..18].copy_from_slice(&((len - 18) as u16).to_le_bytes());
    fmt
}

#[test]
fn switch_opus_skips_seek_prefix_and_range_fields() {
    let mut fmt = fmt(0x3039, 1, 40);
    fmt[24..28].copy_from_slice(&1791_u32.to_le_bytes());
    fmt[36..40].copy_from_slice(&8_u32.to_le_bytes());
    let mut data = vec![0; 8];
    for _ in 0..2 {
        data.extend([0, 0, 0, 3, 0, 0, 0, 0, 0xf8, 0xff, 0xfe]);
    }
    let stream = wem(&fmt, &[], &data);
    assert_eq!(to_wav(&stream), vec![0; 1791]);
    let mut ogg = vec![];
    OpusWemDecoder::new(Cursor::new(stream))
        .unwrap()
        .decode_to_ogg(&mut ogg)
        .unwrap();
    assert_eq!(&ogg[28..36], b"OpusHead");
    assert_eq!(ogg[38], 120);
    data.pop();
    assert!(OpusWemDecoder::new(Cursor::new(wem(&fmt, &[], &data))).is_err());
}

#[test]
fn prefetch_uses_only_complete_opus_packets_and_rewrites_the_last_granule() {
    let mut fmt = fmt(0x3041, 1, 36);
    fmt[24..28].copy_from_slice(&2_760_u32.to_le_bytes());
    fmt[28..32].copy_from_slice(&3_u32.to_le_bytes());
    fmt[32..34].copy_from_slice(&120_u16.to_le_bytes());
    fmt[34] = 1;
    let mut raw = wem(&fmt, &[3, 0, 3, 0, 3, 0], &[0xf8, 0xff, 0xfe].repeat(3));
    raw.pop();
    assert_eq!(to_wav(&raw), vec![0; 1800]);
    let mut ogg = Vec::new();
    OpusWemDecoder::new(Cursor::new(raw))
        .unwrap()
        .decode_to_ogg(&mut ogg)
        .unwrap();
    let mut packets = ogg::PacketReader::new(Cursor::new(&ogg));
    for _ in 0..3 {
        assert!(!packets.read_packet_expected().unwrap().last_in_stream());
    }
    let final_packet = packets.read_packet_expected().unwrap();
    assert!(final_packet.last_in_stream());
    assert_eq!(final_packet.absgp_page(), 1920);
    assert!(packets.read_packet().unwrap().is_none());
    let mut wrapped = vec![];
    encode_ogg_opus_to_wem(Cursor::new(&ogg), &mut wrapped).unwrap();
    assert_eq!(to_wav(&wrapped), vec![0; 1800]);
}

#[test]
fn embedded_ogg_skips_voice_metadata_and_rejects_invalid_offsets_and_channels() {
    let mut raw = vec![];
    encode_wav_to_opus_wem(&pcm(48000, 1, 1300)[..], Cursor::new(&mut raw)).unwrap();
    let mut ogg = vec![];
    OpusWemDecoder::new(Cursor::new(&raw))
        .unwrap()
        .decode_to_ogg(&mut ogg)
        .unwrap();
    let with_prefix = |prefix: u32, channels| {
        let mut wave = b"WAVE".to_vec();
        chunk(&mut wave, b"fmt ", &fmt(0x3040, channels, 36));
        let mut meta = vec![0; 4];
        meta.extend(prefix.to_le_bytes());
        chunk(&mut wave, b"meta", &meta);
        let mut payload = b"text".to_vec();
        payload.extend(&ogg);
        chunk(&mut wave, b"data", &payload);
        let mut wrapped = vec![];
        chunk(&mut wrapped, b"RIFF", &wave);
        wrapped
    };
    let wrapped = with_prefix(4, 1);
    assert_eq!(to_wav(&wrapped), to_wav(&raw));
    let mut out = vec![];
    OpusWemDecoder::new(Cursor::new(&wrapped))
        .unwrap()
        .decode_to_ogg(&mut out)
        .unwrap();
    assert_eq!(out, ogg);
    assert!(OpusWemDecoder::new(Cursor::new(with_prefix(u32::MAX, 1))).is_err());
    assert!(OpusWemDecoder::new(Cursor::new(with_prefix(4, 2))).is_err());
}

#[test]
fn pcmex_recognizes_embedded_opus_in_full_and_prefetched_payloads() {
    let mut raw = vec![];
    encode_wav_to_opus_wem(&pcm(48000, 1, 800)[..], Cursor::new(&mut raw)).unwrap();
    let mut ogg = vec![];
    OpusWemDecoder::new(Cursor::new(&raw))
        .unwrap()
        .decode_to_ogg(&mut ogg)
        .unwrap();
    let mut wrapped = wem(&fmt(0xfffe, 1, 40), &[], &ogg);
    assert_eq!(
        WemReader::new(Cursor::new(&wrapped))
            .unwrap()
            .metadata()
            .codec,
        WemCodec::OpusOgg
    );
    assert_eq!(to_wav(&wrapped), to_wav(&raw));
    let n = wrapped.len() - ogg.len();
    wrapped[n - 4..n].copy_from_slice(&(ogg.len() as u32 + 32).to_le_bytes());
    let reader = WemReader::new(Cursor::new(&wrapped)).unwrap();
    assert_eq!(reader.metadata().format_tag, 0xfffe);
    assert_eq!(reader.metadata().codec, WemCodec::OpusOgg);
    assert_eq!(to_wav(&wrapped), to_wav(&raw));
}

#[test]
fn wave_speaker_mask_matches_the_surround_layout() {
    let mut fmt = fmt(0x3041, 4, 36);
    fmt[20..24].copy_from_slice(&0x603104_u32.to_le_bytes());
    fmt[28..32].copy_from_slice(&1_u32.to_le_bytes());
    fmt[34..].copy_from_slice(&[1, 1]);
    // Two independent, coupled streams, with a self-delimited first packet.
    let raw = wem(&fmt, &[7, 0], &[0xfc, 2, 0xff, 0xfe, 0xfc, 0xff, 0xfe]);
    let mut wave = vec![];
    OpusWemDecoder::new(Cursor::new(&raw))
        .unwrap()
        .decode_to_wav(Cursor::new(&mut wave))
        .unwrap();
    assert_eq!(&wave[40..44], &0x603_u32.to_le_bytes());
    assert_eq!(
        hound::WavReader::new(wave.as_slice()).unwrap().duration(),
        960
    );
}

#[test]
fn decodes_independent_ambisonic_channels_and_rejects_unknown_mappings() {
    let mut fmt = fmt(0x3041, 8, 36);
    fmt[20..24].copy_from_slice(&0x208_u32.to_le_bytes());
    fmt[24..28].copy_from_slice(&960_u32.to_le_bytes());
    fmt[28] = 1;
    fmt[34] = 1;
    fmt[35] = 255;
    let mut payload = [0xf8, 2, 0xff, 0xfe].repeat(7);
    payload.extend([0xf8, 0xff, 0xfe]);
    let raw = wem(&fmt, &[31, 0], &payload);
    assert_eq!(to_wav(&raw), vec![0; 960 * 8]);
    let mut ogg = vec![];
    OpusWemDecoder::new(Cursor::new(raw))
        .unwrap()
        .decode_to_ogg(&mut ogg)
        .unwrap();
    assert_eq!(&ogg[46..57], &[255, 8, 0, 0, 1, 2, 3, 4, 5, 6, 7]);
    for table in [&[][..], &[0, 0], &[30, 0], &[32, 0], &[31, 0, 2, 0]] {
        assert!(OpusWemDecoder::new(Cursor::new(wem(&fmt, table, &payload))).is_err());
    }
    fmt[35] = 2;
    assert!(OpusWemDecoder::new(Cursor::new(wem(&fmt, &[31, 0], &payload))).is_err());
}

#[test]
fn switch_sample_clocks_agree_with_presentation_frames() {
    for (rate, count) in [(48_000u32, 1800u32), (24_000, 900), (16_000, 600)] {
        let mut header = fmt(0x3039, 1, 40);
        header[4..8].copy_from_slice(&rate.to_le_bytes());
        header[24..28].copy_from_slice(&count.to_le_bytes());
        let packets = [0, 0, 0, 3, 0, 0, 0, 0, 0xf8, 0xff, 0xfe].repeat(2);
        let raw = wem(&header, &[], &packets);
        let info = wwise_wem::WemInfo::inspect(&raw).unwrap();
        assert_eq!(info.header.sample_rate, rate);
        assert_eq!(
            (info.sample_rate(), info.samples, info.duration_ms()),
            (48_000, Some(1800), Some(38))
        );
        assert_eq!(to_wav(&raw).len(), 1800);
    }
}

#[test]
fn a_complete_opus_stream_must_reach_its_declared_end() {
    let mut raw = Vec::new();
    encode_wav_to_opus_wem(&pcm(48000, 1, 12048)[..], Cursor::new(&mut raw)).unwrap();
    raw[44..48].copy_from_slice(&48_000u32.to_le_bytes());
    let open = || OpusWemDecoder::new(Cursor::new(&raw)).unwrap();
    assert!(open().decode_to_ogg(Vec::new()).is_err());
    assert!(open().decode_to_wav(Cursor::new(Vec::new())).is_err());
}
