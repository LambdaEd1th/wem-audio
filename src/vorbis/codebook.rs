//! Vorbis codebook library for rebuilding Wwise audio.
//!
//! Wwise audio files use a stripped Vorbis format that references external codebook
//! libraries instead of embedding the full codebook data. This module loads and provides
//! access to these codebook libraries.
//!
//! # Codebook Selection
//!
//! Different games use different codebook libraries. If conversion produces garbled
//! audio or fails with size mismatch errors, try a different codebook:
//!
//! - [`CodebookLibrary::standard()`] - Standard Vorbis codebooks
//! - [`CodebookLibrary::aotuv_603()`] - aoTuV 6.03 tuned codebooks
//! - [`CodebookLibrary::from_file()`] - Load custom codebooks from a file
//!
//! # Example
//!
//! ```no_run
//! use wem_audio::CodebookLibrary;
//!
//! let codebooks = CodebookLibrary::standard();
//!
//! // PvZ2 commonly uses the aoTuV 6.03 set.
//! let codebooks = CodebookLibrary::aotuv_603();
//!
//! // Or load from a custom file
//! let codebooks = CodebookLibrary::from_file("custom_codebooks.bin")?;
//! # Ok::<(), wem_audio::WemError>(())
//! ```

use crate::bit_stream::BitWriter;
use crate::bit_stream::{BitRead, BitSliceReader};
use crate::error::{WemError, WemResult};
use crate::vorbis::helpers::{book_map_type1_quantvals, ilog};
use std::path::Path;
use std::sync::Arc;

/// Packed Vorbis codebooks used to restore stripped Wwise setup packets.
#[derive(Clone)]
pub struct CodebookLibrary {
    storage: CodebookStorage,
}

#[derive(Clone)]
enum CodebookStorage {
    Static(&'static [&'static [u8]]),
    Packed {
        data: Arc<[u8]>,
        offsets: Arc<[usize]>,
    },
}

impl CodebookLibrary {
    /// Returns the embedded standard codebook set without allocating.
    pub const fn standard() -> Self {
        use crate::vorbis::embedded_codebooks::standard::CODEBOOKS;
        Self {
            storage: CodebookStorage::Static(CODEBOOKS),
        }
    }

    /// Returns the embedded aoTuV 6.03 codebook set without allocating.
    pub const fn aotuv_603() -> Self {
        use crate::vorbis::embedded_codebooks::aotuv603::CODEBOOKS;
        Self {
            storage: CodebookStorage::Static(CODEBOOKS),
        }
    }

    /// Load codebooks from a file.
    pub fn from_file<P: AsRef<Path>>(path: P) -> WemResult<Self> {
        let data = std::fs::read(path).map_err(WemError::Io)?;
        Self::from_bytes(&data)
    }

    /// Load codebooks from a byte slice.
    pub fn from_bytes(data: &[u8]) -> WemResult<Self> {
        if data.len() < 4 {
            return Err(WemError::parse("codebook library too short"));
        }

        let len = data.len();
        // Offset to the offset table is in the last 4 bytes
        let table_offset_bytes = [data[len - 4], data[len - 3], data[len - 2], data[len - 1]];
        let table_offset = u32::from_le_bytes(table_offset_bytes) as usize;

        if table_offset > len - 4 {
            return Err(WemError::parse("invalid codebook library offset table"));
        }

        // Table continues until the offset-to-table (last 4 bytes)
        let table_len = len - 4 - table_offset;

        if !table_len.is_multiple_of(4) {
            return Err(WemError::parse("invalid codebook library table size"));
        }

        let count = table_len / 4;
        let mut offsets = Vec::with_capacity(count);
        let table_bytes = &data[table_offset..len - 4];

        for i in 0..count {
            let entry = i * 4;
            let entry_bytes = [
                table_bytes[entry],
                table_bytes[entry + 1],
                table_bytes[entry + 2],
                table_bytes[entry + 3],
            ];
            let offset = u32::from_le_bytes(entry_bytes) as usize;

            if offset > table_offset {
                return Err(WemError::parse("invalid codebook offset"));
            }
            offsets.push(offset);
        }

        // In ww2ogg libraries the trailing table pointer doubles as the
        // end of the last book. Some generators repeat that end offset.
        if !offsets.is_empty() && offsets.last().copied() != Some(table_offset) {
            offsets.push(table_offset);
        }
        validate_offsets(&offsets, table_offset)?;
        Ok(Self {
            storage: CodebookStorage::Packed {
                data: Arc::from(&data[..table_offset]),
                offsets: offsets.into(),
            },
        })
    }

    pub fn len(&self) -> usize {
        match &self.storage {
            CodebookStorage::Static(codebooks) => codebooks.len(),
            CodebookStorage::Packed { offsets, .. } => offsets.len().saturating_sub(1),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get_codebook(&self, index: usize) -> WemResult<&[u8]> {
        match &self.storage {
            CodebookStorage::Static(codebooks) => codebooks
                .get(index)
                .copied()
                .ok_or_else(|| invalid_codebook_index(index)),
            CodebookStorage::Packed { data, offsets } => {
                if index >= offsets.len().saturating_sub(1) {
                    return Err(invalid_codebook_index(index));
                }
                let start = offsets[index];
                let end = offsets[index + 1];
                data.get(start..end)
                    .ok_or_else(|| WemError::codebook("invalid packed codebook range"))
            }
        }
    }

    pub fn codebook_size(&self, index: usize) -> WemResult<usize> {
        Ok(self.get_codebook(index)?.len())
    }

    /// Rebuild a codebook from the library by index and write to output.
    pub(crate) fn rebuild(&self, index: usize, output: &mut BitWriter) -> WemResult<()> {
        let codebook = self.get_codebook(index)?;
        let mut reader = BitSliceReader::new(codebook);
        self.rebuild_internal(&mut reader, Some(codebook.len() as u32), output)
    }

    /// Rebuild a codebook from stripped format using a bit reader.
    ///
    /// This is used for inline codebooks that are not in the library.
    pub(crate) fn rebuild_from_reader<B: BitRead>(
        &self,
        input: &mut B,
        output: &mut BitWriter,
    ) -> WemResult<()> {
        self.rebuild_internal(input, None, output)
    }

    /// Internal rebuild method with optional size validation.
    fn rebuild_internal<B: BitRead>(
        &self,
        input: &mut B,
        codebook_size: Option<u32>,
        output: &mut BitWriter,
    ) -> WemResult<()> {
        // IN: 4 bit dimensions, 14 bit entry count
        let dimensions = input.read_bits(4)?;
        let entries = input.read_bits(14)?;

        validate_shape(entries, dimensions)?;
        // OUT: 24 bit identifier, 16 bit dimensions, 24 bit entry count
        output.write_bits(0x564342, 24); // "BCV"
        output.write_bits(dimensions, 16);
        output.write_bits(entries, 24);

        self.rebuild_codebook_data(input, output, entries, dimensions, codebook_size)
    }

    fn rebuild_codebook_data<B: BitRead>(
        &self,
        input: &mut B,
        output: &mut BitWriter,
        entries: u32,
        dimensions: u32,
        codebook_size: Option<u32>,
    ) -> WemResult<()> {
        // IN/OUT: 1 bit ordered flag
        let ordered = input.read_bits(1)?;
        output.write_bits(ordered, 1);

        if ordered != 0 {
            ordered_lengths(input, entries, Some(output))?;
        } else {
            // IN: 3 bit codeword length length, 1 bit sparse flag
            let codeword_length_length = input.read_bits(3)?;
            let sparse = input.read_bits(1)?;

            if codeword_length_length == 0 || codeword_length_length > 5 {
                return Err(WemError::parse("nonsense codeword length"));
            }

            // OUT: 1 bit sparse flag
            output.write_bits(sparse, 1);

            for _ in 0..entries {
                let mut present_bool = true;

                if sparse != 0 {
                    let present = input.read_bits(1)?;
                    output.write_bits(present, 1);
                    present_bool = present != 0;
                }

                if present_bool {
                    // IN: n bit codeword length-1
                    let codeword_length = input.read_bits(codeword_length_length as u8)?;
                    // OUT: 5 bit codeword length-1
                    output.write_bits(codeword_length, 5);
                }
            }
        }

        // Lookup table
        // IN: 1 bit lookup type
        let lookup_type = input.read_bits(1)?;
        // OUT: 4 bit lookup type
        output.write_bits(lookup_type, 4);

        if lookup_type == 1 {
            self.copy_lookup(input, output, entries, dimensions)?;
        }

        // Check size if specified
        if let Some(size) = codebook_size
            && size != 0
        {
            let bytes_read = input.total_bits_read() / 8 + 1;
            if bytes_read != size as u64 {
                return Err(WemError::size_mismatch(size as u64, bytes_read));
            }
        }

        Ok(())
    }

    fn copy_lookup<B: BitRead>(
        &self,
        input: &mut B,
        output: &mut BitWriter,
        entries: u32,
        dimensions: u32,
    ) -> WemResult<()> {
        let min = input.read_bits(32)?;
        let max = input.read_bits(32)?;
        let value_length = input.read_bits(4)?;
        let sequence_flag = input.read_bits(1)?;
        output.write_bits(min, 32);
        output.write_bits(max, 32);
        output.write_bits(value_length, 4);
        output.write_bits(sequence_flag, 1);

        let quantvals = book_map_type1_quantvals(entries, dimensions);
        for _ in 0..quantvals {
            let val = input.read_bits((value_length + 1) as u8)?;
            output.write_bits(val, (value_length + 1) as u8);
        }
        Ok(())
    }
}

fn validate_shape(entries: u32, dimensions: u32) -> WemResult<()> {
    if entries == 0 || dimensions == 0 {
        return Err(WemError::codebook("zero codebook entries or dimensions"));
    }
    Ok(())
}

fn ordered_lengths<B: BitRead>(
    input: &mut B,
    entries: u32,
    mut output: Option<&mut BitWriter>,
) -> WemResult<()> {
    let initial = input.read_bits(5)?;
    if let Some(writer) = &mut output {
        writer.write_bits(initial, 5);
    }
    let mut remaining = entries;
    // Zero counts are legal gaps. Even those advance the codeword length.
    for _ in initial..32 {
        let width = ilog(remaining);
        let count = input.read_bits(width)?;
        if let Some(writer) = &mut output {
            writer.write_bits(count, width);
        }
        remaining = remaining
            .checked_sub(count)
            .ok_or_else(|| WemError::codebook("ordered codebook run exceeds entry count"))?;
        if remaining == 0 {
            return Ok(());
        }
    }
    Err(WemError::codebook("ordered codeword length exceeds 32"))
}

/// Walk native Vorbis codebooks even when they can be copied verbatim.
pub(super) fn validate_full_setup(payload: &[u8]) -> WemResult<()> {
    let mut input = BitSliceReader::new(payload);
    let count = input.read_bits(8)? + 1;
    for _ in 0..count {
        if input.read_bits(24)? != 0x564342 {
            return Err(WemError::codebook("invalid Vorbis codebook signature"));
        }
        let dimensions = input.read_bits(16)?;
        let entries = input.read_bits(24)?;
        validate_shape(entries, dimensions)?;
        if input.read_bit()? {
            ordered_lengths(&mut input, entries, None)?;
        } else if input.read_bit()? {
            for _ in 0..entries {
                if input.read_bit()? {
                    input.skip(5)?;
                }
            }
        } else {
            input.skip(u64::from(entries) * 5)?;
        }
        let lookup = input.read_bits(4)?;
        let values = match lookup {
            0 => continue,
            1 => u64::from(book_map_type1_quantvals(entries, dimensions)),
            2 => u64::from(entries) * u64::from(dimensions),
            _ => return Err(WemError::codebook("invalid Vorbis lookup type")),
        };
        input.skip(64)?;
        let width = input.read_bits(4)? + 1;
        input.skip(1 + values * u64::from(width))?;
    }
    Ok(())
}

fn validate_offsets(offsets: &[usize], data_len: usize) -> WemResult<()> {
    if offsets.is_empty() {
        if data_len == 0 {
            return Ok(());
        }
        return Err(WemError::codebook(
            "packed codebook table has no end offset",
        ));
    }
    if offsets[0] != 0 {
        return Err(WemError::codebook(
            "first packed codebook offset is not zero",
        ));
    }
    if offsets.last().copied() != Some(data_len) {
        return Err(WemError::codebook(
            "last packed codebook offset does not match data length",
        ));
    }
    if offsets.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(WemError::codebook(
            "packed codebook offsets are not monotonic",
        ));
    }
    Ok(())
}

fn invalid_codebook_index(index: usize) -> WemError {
    let id = i32::try_from(index).unwrap_or(i32::MAX);
    WemError::invalid_codebook_id(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_sets_are_non_empty_and_zero_copy_when_cloned() {
        let standard = CodebookLibrary::standard();
        let cloned = standard.clone();
        let aotuv = CodebookLibrary::aotuv_603();
        assert!(!standard.is_empty());
        assert_eq!(standard.len(), aotuv.len());
        assert!(std::ptr::eq(
            standard.get_codebook(0).unwrap().as_ptr(),
            cloned.get_codebook(0).unwrap().as_ptr()
        ));
        assert!((0..standard.len()).any(
            |index| standard.get_codebook(index).unwrap() != aotuv.get_codebook(index).unwrap()
        ));
    }

    #[test]
    fn lookup_uses_results_instead_of_sentinel_sizes() {
        let standard = CodebookLibrary::standard();
        assert_eq!(
            standard.codebook_size(0).unwrap(),
            standard.get_codebook(0).unwrap().len()
        );
        assert!(standard.get_codebook(standard.len()).is_err());
        assert!(standard.codebook_size(usize::MAX).is_err());
    }

    #[test]
    fn rejects_malformed_packed_tables() {
        assert!(CodebookLibrary::from_bytes(&[0, 1, 2]).is_err());
        let mut data = vec![0u8; 8];
        data[4] = 100;
        assert!(CodebookLibrary::from_bytes(&data).is_err());
        for offset in 5..8 {
            data[4] = offset;
            assert!(CodebookLibrary::from_bytes(&data).is_err());
        }
    }

    #[test]
    fn rebuilds_all_embedded_codebooks_and_the_final_packed_entry() {
        for library in [CodebookLibrary::aotuv_603(), CodebookLibrary::standard()] {
            let mut packed = Vec::new();
            let mut offsets = Vec::new();
            for id in 0..library.len() {
                offsets.push(packed.len() as u32);
                packed.extend_from_slice(library.get_codebook(id).unwrap());
                library.rebuild(id, &mut BitWriter::new()).unwrap();
            }
            offsets.push(packed.len() as u32);
            for offset in offsets {
                packed.extend_from_slice(&offset.to_le_bytes());
            }
            let restored = CodebookLibrary::from_bytes(&packed).unwrap();
            assert_eq!(restored.len(), library.len());
            let last = library.len() - 1;
            assert_eq!(
                restored.get_codebook(last).unwrap(),
                library.get_codebook(last).unwrap()
            );
        }
    }

    #[test]
    fn rejects_empty_dimensions_entries_and_overlong_ordered_runs() {
        for (dims, entries) in [(1, 0), (0, 1), (1, 1)] {
            let mut bits = BitWriter::new();
            bits.write_bits(dims, 4);
            bits.write_bits(entries, 14);
            bits.write_bits(1, 1);
            bits.write_bits(31, 5);
            bits.write_bits(0, 1);
            let payload = bits.into_inner();
            let result = CodebookLibrary::standard()
                .rebuild_from_reader(&mut BitSliceReader::new(&payload), &mut BitWriter::new());
            assert!(matches!(result, Err(WemError::Codebook { .. })));
        }
        assert!(matches!(
            validate_full_setup(b"\0BCV\0\0\x01\0\0"),
            Err(WemError::Codebook { .. })
        ));
        assert!(validate_full_setup(b"\0BCV\x01\0\xff\xff\xff\0").is_err());
    }
}
