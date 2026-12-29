# wem-audio

A standalone Rust library for inspecting, decoding and writing Wwise WEM
audio on desktop and WebAssembly.

```toml
[dependencies]
wem-audio = { git = "https://github.com/LambdaEd1th/wem-audio.git" }
```

## Conversions

| Codec | Read | Write |
| --- | --- | --- |
| PCM | RIFF or RIFX to WAV | Integer PCM WAV to WEM |
| Platinum ADPCM | `0x8311` and 260-byte-per-channel `0x0002` blocks | PCM16 WAV to PTADPCM, 36 or 260 bytes per channel |
| Wwise IMA ADPCM | `0x0002` and legacy `0x0069`, including Xbox stereo | PCM16 WAV to `0x0002` |
| Vorbis | Restore Ogg Vorbis or decode WAV | Ogg Vorbis to self-contained WEM |
| Opus | Switch `0x3039`, Ogg `0x3040` and seek-table `0x3041` to Ogg Opus or PCM16 WAV | Wrap Ogg Opus as `0x3040` or encode mono/stereo PCM16 WAV as `0x3041` |
| AAC | Extract AAC or decode WAV | Wrap AAC/M4A |

Use `inspect_wem` or `WemReader` to get both the source `format_tag` and
the resolved `codec`. `decode_wem_to_wav` selects the decoder. For PvZ2
Vorbis, select the embedded aoTuV 6.03 codebooks.

```rust,no_run
use std::fs::File;
use wem_audio::{CodebookLibrary, WemDecodeOptions, decode_wem_to_wav};

let options = WemDecodeOptions::new()
    .with_vorbis_codebooks(CodebookLibrary::aotuv_603());
decode_wem_to_wav(File::open("audio.wem")?, File::create("audio.wav")?, &options)?;
# Ok::<(), wem_audio::WemError>(())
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
  file. Embedded codebook tables are shared across decoders.

## Features and tests

The default `transcode` feature enables all codecs and WAV decoding. Use
`default-features = false` for container inspection alone, or select
`wav` (PCM and ADPCM encoding), `vorbis`, `opus` or `aac` individually.

Run `cargo test --all-features`. To include local WEM samples, set
`WEM_AUDIO_ADPCM_SAMPLE` and `WEM_AUDIO_VORBIS_SAMPLE` to their paths.

## License

[AGPL-3.0-or-later](LICENSE). See [third-party notices](THIRD_PARTY_NOTICES.md).
