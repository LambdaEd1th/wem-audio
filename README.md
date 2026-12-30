# wwise-wem

A standalone Rust library for inspecting, decoding and writing Wwise WEM
audio on desktop and WebAssembly.

```toml
[dependencies]
wwise-wem = { git = "https://github.com/LambdaEd1th/wwise-wem.git" }
```

## Conversions

| Codec | Read | Write |
| --- | --- | --- |
| PCM | Integer PCM or 32-bit IEEE float, RIFF or RIFX to WAV | Integer PCM WAV to WEM |
| Platinum ADPCM | `0x8311` and 260-byte-per-channel `0x0002` blocks | PCM16 WAV to PTADPCM, 36 or 260 bytes per channel |
| Wwise IMA ADPCM | `0x0002` and legacy `0x0069`, including Xbox stereo | PCM16 WAV to `0x0002` |
| Vorbis | Restore Ogg Vorbis or decode WAV | Ogg Vorbis to self-contained WEM |
| Opus | Switch `0x3039`, Ogg `0x3040` and seek-table `0x3041` to Ogg Opus or PCM16 WAV | Wrap Ogg Opus as `0x3040` or encode mono/stereo PCM16 WAV as `0x3041` |
| AAC | Extract original ADTS or MP4 payload, or decode WAV | Wrap ADTS AAC or an MP4/M4A containing AAC |

Use `inspect_wem` or `WemReader` to get both the source `format_tag` and
the resolved `codec`. `decode_wem_to_wav` selects the decoder. For PvZ2
Vorbis, select the embedded aoTuV 6.03 codebooks.

```rust,no_run
use std::fs::File;
use wwise_wem::{CodebookLibrary, WemDecodeOptions, decode_wem_to_wav};

let options = WemDecodeOptions::new()
    .with_vorbis_codebooks(CodebookLibrary::aotuv_603());
decode_wem_to_wav(File::open("audio.wem")?, File::create("audio.wav")?, &options)?;
# Ok::<(), wwise_wem::WemError>(())
```

## Choosing an encoder

- `AdpcmWemEncoder::new` produces PvZ2-style PTADPCM (`0x8311`). Choose
  `AdpcmWemEncoder::with_format(input, AdpcmFormat::Ima)` for classic IMA
  or `AdpcmFormat::PtAdpcmLarge` for 512-sample blocks. The last block is
  padded with silence. Earlier versions wrote IMA data under the PTADPCM
  tag. Those files cannot be reliably distinguished by their header alone.
- `OpusWemDecoder::decode_to_ogg` and `encode_ogg_opus_to_wem` preserve
  compressed packets. A complete embedded Ogg stream retains its tags and
  output gain. `encode_wav_to_opus_wem` resamples to 48 kHz and encodes new
  packets. Opus WAV output applies pre-skip and end trimming.
- `VorbisWemEncoder` and `VorbisWemDecoder` convert between WEM and Ogg
  Vorbis. For native WAV decoding the intermediate Ogg uses a temporary
  file. Embedded codebook tables are shared across decoders. A valid single
  loop round-trips through `LoopStart` and `LoopEnd` with an exclusive end.
- AAC decoding supports leading and trailing MP4 indexes. A validated
  `iTunSMPB` or a simple edit list can trim the WAV once. Extraction via
  `WemReader::extract_aac` always copies the original available bytes.

## Container metadata

`WemInfo::inspect(&bytes)` and `WemReader::info()` work without codec
features. `info.header.sample_rate` keeps the original clock, while
`info.samples`, `info.loop_range` and `info.sample_rate()` share a playback
clock (48 kHz for Opus). Durations describe the full stream when known.
For bank prefixes, check `info.is_complete()` and `info.header.data_size`
before using the payload as a complete file. Vorbis previews use complete
packets and report the playable end of the excerpt.

To inspect and decode the same input, create a `WemReader` over a borrowed
`Cursor<&[u8]>` or buffered file, then call `reader.decode_to_wav`.
This reuses the parsed chunk table.

## Features and tests

The default `transcode` feature enables all codecs and WAV decoding. Use
`default-features = false` for container inspection alone, or select
`wav` (PCM and ADPCM encoding), `vorbis`, `opus` or `aac` individually.

Run `cargo test --all-features` for the self-contained suite or
`cargo test --no-default-features` for inspection alone. To exercise local
samples, set `WWISE_WEM_ADPCM_SAMPLE` and `WWISE_WEM_VORBIS_SAMPLE` to
their paths and run `cargo test --all-features --test codec_roundtrip -- --ignored`.
Missing or invalid paths fail these explicit tests.

## License

[AGPL-3.0-or-later](LICENSE). See [third-party notices](THIRD_PARTY_NOTICES.md).
