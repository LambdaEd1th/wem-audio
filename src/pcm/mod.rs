#[cfg_attr(not(feature = "transcode"), allow(dead_code))]
mod decoder;
mod encoder;

#[cfg(feature = "transcode")]
pub(crate) use decoder::{PcmParams, process_pcm};
pub use encoder::PcmWemEncoder;

#[cfg(any(feature = "transcode", feature = "opus"))]
pub(crate) fn writer<W: std::io::Write + std::io::Seek>(
    output: W,
    channels: u16,
    sample_rate: u32,
    frames: u64,
) -> crate::WemResult<hound::WavWriter<W>> {
    let align = channels
        .checked_mul(2)
        .filter(|&n| n > 0)
        .ok_or_else(|| crate::WemError::size_overflow("PCM16 block alignment"))?;
    if sample_rate.checked_mul(align.into()).is_none()
        || frames > u64::from(u32::MAX - 68) / u64::from(align)
    {
        return Err(crate::WemError::size_overflow("PCM16 WAV"));
    }
    Ok(hound::WavWriter::new(
        output,
        hound::WavSpec {
            channels,
            sample_rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?)
}
