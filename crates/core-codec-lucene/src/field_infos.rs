// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/codecs/lucene94/Lucene94FieldInfosFormat.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// .fnm file; codec name "Lucene94FieldInfos"; body ints little-endian.

use std::collections::BTreeMap;

use crate::codec_util::{self, ID_LENGTH};
use crate::input::ByteSliceInput;
use crate::{CorruptIndex, Result};

pub const CODEC_NAME: &str = "Lucene94FieldInfos";
pub const FORMAT_START: i32 = 0;
pub const FORMAT_PARENT_FIELD: i32 = 1;
pub const FORMAT_DOCVALUE_SKIPPER: i32 = 2;
pub const FORMAT_CURRENT: i32 = FORMAT_DOCVALUE_SKIPPER;

const STORE_TERMVECTOR: u8 = 0x1;
const OMIT_NORMS: u8 = 0x2;
const STORE_PAYLOADS: u8 = 0x4;
const SOFT_DELETES_FIELD: u8 = 0x8;
const PARENT_FIELD_FIELD: u8 = 0x10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexOptions {
    None,
    Docs,
    DocsAndFreqs,
    DocsAndFreqsAndPositions,
    DocsAndFreqsAndPositionsAndOffsets,
    DocsAndCustomFreqs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocValuesType {
    None,
    Numeric,
    Binary,
    Sorted,
    SortedSet,
    SortedNumeric,
}

impl DocValuesType {
    /// DocValuesType.name()
    pub fn name(self) -> &'static str {
        match self {
            DocValuesType::None => "NONE",
            DocValuesType::Numeric => "NUMERIC",
            DocValuesType::Binary => "BINARY",
            DocValuesType::Sorted => "SORTED",
            DocValuesType::SortedSet => "SORTED_SET",
            DocValuesType::SortedNumeric => "SORTED_NUMERIC",
        }
    }
}

#[derive(Debug, Clone)]
pub struct FieldInfo {
    pub name: String,
    pub number: i32,
    pub store_term_vector: bool,
    pub omit_norms: bool,
    pub store_payloads: bool,
    pub soft_deletes: bool,
    pub parent_field: bool,
    pub index_options: IndexOptions,
    pub doc_values: DocValuesType,
    pub doc_values_skip_index: u8,
    pub dv_gen: i64,
    pub attributes: BTreeMap<String, String>,
    pub point_data_dims: i32,
    pub point_index_dims: i32,
    pub point_num_bytes: i32,
    pub vector_dimension: i32,
    pub vector_encoding: u8,   // 0=BYTE, 1=FLOAT32
    pub vector_similarity: u8, // ordinal
}

impl IndexOptions {
    fn to_byte(self) -> u8 {
        match self {
            IndexOptions::None => 0,
            IndexOptions::Docs => 1,
            IndexOptions::DocsAndFreqs => 2,
            IndexOptions::DocsAndFreqsAndPositions => 3,
            IndexOptions::DocsAndFreqsAndPositionsAndOffsets => 4,
            IndexOptions::DocsAndCustomFreqs => 5,
        }
    }
}

impl DocValuesType {
    fn to_byte(self) -> u8 {
        match self {
            DocValuesType::None => 0,
            DocValuesType::Numeric => 1,
            DocValuesType::Binary => 2,
            DocValuesType::Sorted => 3,
            DocValuesType::SortedSet => 4,
            DocValuesType::SortedNumeric => 5,
        }
    }
}

impl FieldInfo {
    fn bits(&self) -> u8 {
        let mut bits = 0;
        if self.store_term_vector {
            bits |= STORE_TERMVECTOR;
        }
        if self.omit_norms {
            bits |= OMIT_NORMS;
        }
        if self.store_payloads {
            bits |= STORE_PAYLOADS;
        }
        if self.soft_deletes {
            bits |= SOFT_DELETES_FIELD;
        }
        if self.parent_field {
            bits |= PARENT_FIELD_FIELD;
        }
        bits
    }
}

/// Lucene94FieldInfosFormat.write: `fields` in field-number order, each
/// with its attributes in the iteration order of its java.util map.
pub fn write(fields: &[(&FieldInfo, Vec<(&str, &str)>)], segment_id: &[u8; ID_LENGTH], suffix: &str) -> Vec<u8> {
    let mut out = crate::output::Output::new();
    out.write_index_header(CODEC_NAME, FORMAT_CURRENT, segment_id, suffix);
    out.write_vint(fields.len() as u32);
    for (fi, attrs) in fields {
        out.write_string(&fi.name);
        out.write_vint(fi.number as u32);
        out.write_u8(fi.bits());
        out.write_u8(fi.index_options.to_byte());
        out.write_u8(fi.doc_values.to_byte());
        out.write_u8(fi.doc_values_skip_index);
        out.write_le_i64(fi.dv_gen);
        out.write_map_of_strings(attrs);
        out.write_vint(fi.point_data_dims as u32);
        if fi.point_data_dims != 0 {
            out.write_vint(fi.point_index_dims as u32);
            out.write_vint(fi.point_num_bytes as u32);
        }
        out.write_vint(fi.vector_dimension as u32);
        out.write_u8(fi.vector_encoding);
        out.write_u8(fi.vector_similarity);
    }
    out.write_footer();
    out.buf
}

/// Lucene94FieldInfosFormat.read over a fully loaded .fnm file.
pub fn read(file: &[u8], segment_id: &[u8; ID_LENGTH], suffix: &str) -> Result<Vec<FieldInfo>> {
    codec_util::check_footer(file)?;
    let mut input = ByteSliceInput::new(file);
    let format = codec_util::check_index_header(
        &mut input,
        CODEC_NAME,
        FORMAT_START,
        FORMAT_CURRENT,
        Some(segment_id),
        suffix,
    )?;

    let size = input.read_vint()?;
    let mut infos = Vec::with_capacity(size.max(0) as usize);
    for _ in 0..size {
        let name = input.read_string()?;
        let number = input.read_vint()?;
        if number < 0 {
            return Err(CorruptIndex::msg(input.position(), "invalid field number"));
        }
        let bits = input.read_u8()?;
        if bits & 0xC0 != 0 {
            return Err(CorruptIndex::msg(input.position(), "unused field bits set"));
        }
        let index_options = match input.read_u8()? {
            0 => IndexOptions::None,
            1 => IndexOptions::Docs,
            2 => IndexOptions::DocsAndFreqs,
            3 => IndexOptions::DocsAndFreqsAndPositions,
            4 => IndexOptions::DocsAndFreqsAndPositionsAndOffsets,
            5 => IndexOptions::DocsAndCustomFreqs,
            b => return Err(CorruptIndex::msg(input.position(), format!("invalid IndexOptions {b}"))),
        };
        let doc_values = match input.read_u8()? {
            0 => DocValuesType::None,
            1 => DocValuesType::Numeric,
            2 => DocValuesType::Binary,
            3 => DocValuesType::Sorted,
            4 => DocValuesType::SortedSet,
            5 => DocValuesType::SortedNumeric,
            b => return Err(CorruptIndex::msg(input.position(), format!("invalid DocValuesType {b}"))),
        };
        let doc_values_skip_index = if format >= FORMAT_DOCVALUE_SKIPPER {
            input.read_u8()?
        } else {
            0
        };
        let dv_gen = input.read_le_i64()?;
        let attributes = input.read_map_of_strings()?;
        let point_data_dims = input.read_vint()?;
        let (point_index_dims, point_num_bytes) = if point_data_dims != 0 {
            (input.read_vint()?, input.read_vint()?)
        } else {
            (point_data_dims, 0)
        };
        let vector_dimension = input.read_vint()?;
        let vector_encoding = input.read_u8()?;
        let vector_similarity = input.read_u8()?;

        infos.push(FieldInfo {
            name,
            number,
            store_term_vector: bits & STORE_TERMVECTOR != 0,
            omit_norms: bits & OMIT_NORMS != 0,
            store_payloads: bits & STORE_PAYLOADS != 0,
            soft_deletes: bits & SOFT_DELETES_FIELD != 0,
            parent_field: format >= FORMAT_PARENT_FIELD && bits & PARENT_FIELD_FIELD != 0,
            index_options,
            doc_values,
            doc_values_skip_index,
            dv_gen,
            attributes,
            point_data_dims,
            point_index_dims,
            point_num_bytes,
            vector_dimension,
            vector_encoding,
            vector_similarity,
        });
    }
    Ok(infos)
}
