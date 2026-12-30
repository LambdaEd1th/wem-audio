#![cfg(feature = "vorbis")]

use std::io::Cursor;
use wwise_wem::{VorbisWemDecoder, VorbisWemEncoder, WemInfo};

const LOOP: &[u8] = include_bytes!("fixtures/silence-loop.ogg");

#[test]
fn preserves_a_single_loop_through_ogg_and_wem() {
    let mut ogg = LOOP.to_vec();
    for _ in 0..2 {
        let wem = VorbisWemEncoder::new(Cursor::new(ogg))
            .encode_to_vec()
            .unwrap();
        let info = WemInfo::inspect(&wem).unwrap();
        assert_eq!(info.loop_range, Some(240..4800));
        assert!(info.is_complete());
        ogg = Vec::new();
        VorbisWemDecoder::new(Cursor::new(wem))
            .unwrap()
            .decode_to_ogg(&mut ogg)
            .unwrap();
    }
}

#[test]
fn writes_sizes_relative_to_the_riff_start() {
    let mut output = Cursor::new(vec![0x5a; 128]);
    output.set_position(128);
    VorbisWemEncoder::new(Cursor::new(LOOP))
        .encode(&mut output)
        .unwrap();
    assert_eq!(output.position(), output.get_ref().len() as u64);
    let bytes = output.into_inner();
    assert_eq!(&bytes[..128], &[0x5a; 128]);
    let info = WemInfo::inspect(&bytes[128..]).unwrap();
    assert!(info.is_complete());
    assert_eq!(info.header.declared_riff_size, info.header.file_size);
}
