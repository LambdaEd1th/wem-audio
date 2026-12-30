//! These tests also run in a metadata-only build, as used by sound banks.
use std::io::Cursor;
use wwise_wem::{WemCodec, WemInfo, WemReader, is_ogg_opus};

fn chunk(out: &mut Vec<u8>, id: &[u8; 4], bytes: &[u8]) {
    out.extend(id);
    out.extend((bytes.len() as u32).to_le_bytes());
    out.extend(bytes);
    if bytes.len() % 2 == 1 {
        out.push(0);
    }
}

fn wrap(codec: WemCodec, rate: u32, count: u32, payload: &[u8]) -> Vec<u8> {
    let mut bytes = b"RIFF....WAVE".to_vec();
    let mut fmt = [0; 28];
    fmt[..2].copy_from_slice(&codec.format_tag().to_le_bytes());
    fmt[2] = 2;
    fmt[4..8].copy_from_slice(&rate.to_le_bytes());
    fmt[12] = 4;
    fmt[14] = 16;
    fmt[16] = 10;
    fmt[24..28].copy_from_slice(&count.to_le_bytes());
    chunk(&mut bytes, b"fmt ", &fmt);
    chunk(&mut bytes, b"data", payload);
    let size = (bytes.len() - 8) as u32;
    bytes[4..8].copy_from_slice(&size.to_le_bytes());
    bytes
}

#[test]
fn preserves_full_timing_and_reports_available_bytes_for_a_bank_prefix() {
    let mut data = wrap(WemCodec::OpusNx, 24_000, 900, &[0; 16]);
    let full = WemInfo::inspect(&data).unwrap();
    assert!(full.is_complete());
    data.truncate(data.len() - 5);
    let mut reader = WemReader::new(Cursor::new(&data)).unwrap();
    let info = reader.info();
    assert!(!info.is_complete());
    assert_eq!(info.header.data_size, 11);
    assert_eq!(info.header.sample_rate, 24_000);
    assert_eq!(info.sample_rate(), 48_000);
    assert_eq!(info.samples, Some(1_800));
    assert_eq!(info.duration_ms(), Some(38));
    assert_eq!(full.samples, info.samples);
    assert_eq!(reader.info(), info);
}

#[test]
fn inspects_aac_edit_lists_without_a_codec_backend() {
    let mp4 = include_bytes!("fixtures/silence.m4a");
    let wem = wrap(WemCodec::Aac, 48_000, 0, mp4);
    let info = WemInfo::inspect(&wem).unwrap();
    assert_eq!(info.samples, Some(12_048));
    assert_eq!(info.duration_ms(), Some(251));
    // A different media clock cannot be interpreted as this WEM's frames.
    let mismatch = wrap(WemCodec::Aac, 32_000, 0, mp4);
    assert_eq!(WemInfo::inspect(&mismatch).unwrap().samples, None);
}

#[test]
fn inspects_ogg_lacing_before_classifying_pcmex() {
    let mut page = vec![0; 29];
    page[..4].copy_from_slice(b"OggS");
    page[26..].copy_from_slice(&[2, 19, 10]);
    page.extend(b"OpusHead");
    page.extend([0; 21]);
    assert!(is_ogg_opus(&page));
    assert!(!is_ogg_opus(&page[..36]));
    let mut bytes = wrap(WemCodec::ExtensiblePcm, 48_000, 0, &page);
    for _ in 0..2 {
        assert_eq!(
            WemInfo::inspect(&bytes).unwrap().header.codec,
            WemCodec::OpusOgg
        );
        bytes.pop();
    }
    page[27] = 0;
    assert!(!is_ogg_opus(&page));
}

#[test]
fn excludes_bytes_after_riff_and_rejects_crossing_data() {
    let mut bytes = wrap(WemCodec::Pcm, 48_000, 0, &[0; 12]);
    bytes.extend(b"next file");
    let info = WemInfo::inspect(&bytes).unwrap();
    assert_eq!(info.samples, Some(3));
    assert!(info.is_complete());
    let pos = info.header.data_offset as usize - 4;
    bytes[pos..pos + 4].copy_from_slice(&16_u32.to_le_bytes());
    assert!(WemInfo::inspect(&bytes).is_none());
}
