#![cfg(feature = "aac")]

use std::io::Cursor;
use wwise_wem::{AacWemEncoder, extract_wem_aac, probe_aac_bytes};

// FFmpeg anullsrc=r=48000:cl=stereo, 0.251 s. MP4 files use the default
// moov-at-end layout. None of these fixtures contain user or game assets.
const M4A: &[u8] = include_bytes!("fixtures/silence.m4a");
const ADTS: &[u8] = include_bytes!("fixtures/silence.aac");
const ALAC: &[u8] = include_bytes!("fixtures/silence-alac.m4a");

fn wrap(bytes: &[u8]) -> Vec<u8> {
    let meta = probe_aac_bytes(bytes.to_vec(), None).unwrap();
    assert_eq!((meta.channels, meta.sample_rate), (2, 48_000));
    let mut out = Vec::new();
    AacWemEncoder::new(Cursor::new(bytes), meta)
        .unwrap()
        .encode(&mut out)
        .unwrap();
    out
}

#[test]
fn probes_aac_tracks_and_rejects_alac_in_the_same_container() {
    assert!(probe_aac_bytes(ALAC.to_vec(), Some("m4a")).is_err());
    for raw in [M4A, ADTS] {
        let mut out = Vec::new();
        extract_wem_aac(Cursor::new(wrap(raw)), &mut out).unwrap();
        assert_eq!(raw, out);
    }
}

#[cfg(feature = "transcode")]
fn frames(wem: Vec<u8>) -> u32 {
    let mut out = Vec::new();
    wwise_wem::decode_wem_to_wav(Cursor::new(wem), Cursor::new(&mut out), &Default::default())
        .unwrap();
    hound::WavReader::new(&out[..]).unwrap().duration()
}

#[test]
#[cfg(feature = "transcode")]
fn tail_index_and_single_edit_are_read_relative_to_the_audio_payload() {
    assert_eq!(frames(wrap(M4A)), 12_048);
    assert_eq!(frames(wrap(ADTS)), 13_312);
}

#[cfg(feature = "transcode")]
mod timing {
    use super::*;
    use wwise_wem::WemInfo;

    fn offset(bytes: &[u8], key: &[u8; 4]) -> usize {
        bytes.windows(4).position(|s| s == key).unwrap()
    }

    #[test]
    fn decodes_only_available_complete_packets_in_a_fast_start_prefix() {
        // Move moov in front of this single-chunk silent file and adjust stco.
        let mut bytes = M4A.to_vec();
        let moov = offset(&bytes, b"moov") - 4;
        let mdat = offset(&bytes, b"mdat") - 4;
        let start = mdat + 8 + bytes.len() - moov;
        let stco = offset(&bytes, b"stco") + 12;
        bytes[stco..stco + 4].copy_from_slice(&(start as u32).to_be_bytes());
        bytes[mdat..].rotate_left(moov - mdat);
        let mut wem = wrap(&bytes);
        assert_eq!(frames(wem.clone()), 12_048);
        wem.truncate(wem.len() - 32);
        let info = WemInfo::inspect(&wem).unwrap();
        assert!(info.header.is_prefetch());
        assert_eq!(info.samples, Some(12_048));
        let n = frames(wem);
        assert!(n > 0 && n < 12_048 && n.is_multiple_of(1024));
    }

    fn tagged(frames: u64) -> Vec<u8> {
        fn atom(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
            let mut v = ((data.len() + 8) as u32).to_be_bytes().to_vec();
            v.extend(tag);
            v.extend(data);
            v
        }
        let mut item = atom(b"mean", b"\0\0\0\0com.apple.iTunes");
        item.extend(atom(b"name", b"\0\0\0\0iTunSMPB"));
        let value = format!("\0\0\0\x01\0\0\0\0 00000000 00000840 00000200 {frames:016X} 00000000");
        item.extend(atom(b"data", value.as_bytes()));
        let tag = atom(b"----", &item);
        let mut bytes = M4A.to_vec();
        let pos = offset(&bytes, b"ilst") - 4;
        let len = u32::from_be_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
        for key in [b"moov", b"udta", b"meta", b"ilst"] {
            let i = offset(&bytes, key) - 4;
            let n = u32::from_be_bytes(bytes[i..i + 4].try_into().unwrap());
            bytes[i..i + 4].copy_from_slice(&(n + tag.len() as u32).to_be_bytes());
        }
        bytes.splice(pos + len..pos + len, tag);
        wrap(&bytes)
    }

    #[test]
    fn validates_gapless_length_and_does_not_apply_the_edit_twice() {
        let valid = tagged(10_448);
        assert_eq!(WemInfo::inspect(&valid).unwrap().samples, Some(10_448));
        assert_eq!(frames(valid), 10_448);
        assert_eq!(frames(tagged(10_449)), 12_048);
    }
}
