// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/backward-codecs/src/java/org/apache/lucene/backward_codecs/lucene90/blocktree/Lucene90BlockTreeTermsReader.java
//   lucene/backward-codecs/src/java/org/apache/lucene/backward_codecs/lucene90/blocktree/FieldReader.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// The Lucene 9.0 BlockTree terms dictionary as its reader opens it: the
// .tmd metadata (per field: the root block's code, the statistics, the
// first and last terms, where the field's FST terms index starts in .tip
// and that FST's metadata), the headers of .tim and .tip, and the root
// block of a field. Its blocks are laid out as the Lucene 10.3 dictionary's
// (terms::enumerate_terms_with walks them); the postings format that wrote
// it decodes the terms' metadata. The FST index serves seeks, which this
// node does not do: enumeration starts at the root block the root code
// names.

use crate::codec_util::{self, ID_LENGTH};
use crate::field_infos::IndexOptions;
use crate::fst::FstMetadata;
use crate::input::ByteSliceInput;
use crate::{CorruptIndex, Result};

pub const TERMS_EXTENSION: &str = "tim";
pub const TERMS_CODEC_NAME: &str = "BlockTreeTermsDict";
pub const TERMS_INDEX_EXTENSION: &str = "tip";
pub const TERMS_INDEX_CODEC_NAME: &str = "BlockTreeTermsIndex";
pub const TERMS_META_EXTENSION: &str = "tmd";
pub const TERMS_META_CODEC_NAME: &str = "BlockTreeTermsMeta";

pub const VERSION_START: i32 = 0;
/// the block codes in the index are MSB-first vlongs from this version
pub const VERSION_MSB_VLONG_OUTPUT: i32 = 1;
/// the FST index may hold continuous arcs from this version
pub const VERSION_FST_CONTINUOUS_ARCS: i32 = 2;
pub const VERSION_CURRENT: i32 = VERSION_FST_CONTINUOUS_ARCS;

pub const OUTPUT_FLAGS_NUM_BITS: u32 = 2;
pub const OUTPUT_FLAGS_MASK: i64 = 0x3;
pub const OUTPUT_FLAG_IS_FLOOR: i64 = 0x1;
pub const OUTPUT_FLAG_HAS_TERMS: i64 = 0x2;

/// One field of the dictionary (FieldReader).
#[derive(Debug, Clone)]
pub struct FieldTerms {
    pub field_number: i32,
    pub num_terms: i64,
    /// the root block's index output (its code, then its floor data)
    pub root_code: Vec<u8>,
    pub root_block_fp: u64,
    pub sum_total_term_freq: i64,
    pub sum_doc_freq: i64,
    pub doc_count: i32,
    pub min_term: Vec<u8>,
    pub max_term: Vec<u8>,
    /// where the field's FST starts in .tip
    pub index_start_fp: u64,
    pub index: FstMetadata,
}

/// The .tmd file of a dictionary.
#[derive(Debug, Clone)]
pub struct TermsMeta {
    pub version: i32,
    pub fields: Vec<FieldTerms>,
    /// the lengths of .tip and .tim (their checksums are at their ends)
    pub index_length: i64,
    pub terms_length: i64,
}

/// Lucene90BlockTreeTermsReader.readMSBVLong
pub fn read_msb_vlong(input: &mut ByteSliceInput) -> Result<i64> {
    let mut l = 0i64;
    loop {
        let b = input.read_u8()?;
        l = (l << 7) | (b & 0x7F) as i64;
        if b & 0x80 == 0 {
            return Ok(l);
        }
    }
}

/// FieldReader.readVLongOutput: a block's code in an index output.
pub fn read_vlong_output(input: &mut ByteSliceInput, version: i32) -> Result<i64> {
    if version >= VERSION_MSB_VLONG_OUTPUT {
        read_msb_vlong(input)
    } else {
        input.read_vlong()
    }
}

fn read_bytes_ref(input: &mut ByteSliceInput) -> Result<Vec<u8>> {
    let len = input.read_vint()?;
    if len < 0 {
        return Err(CorruptIndex::msg(input.position(), format!("invalid bytes length: {len}")));
    }
    Ok(input.read_bytes(len as usize)?.to_vec())
}

/// The .tmd file (whole buffer): its header, the postings reader's own
/// header (`postings_init`: PostingsReaderBase.init on the metadata), the
/// fields, the lengths of .tip and .tim. `lookup` gives a field number's
/// index options; `max_doc` bounds the fields' document counts.
pub fn read_terms_meta(
    tmd: &[u8],
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
    max_doc: i32,
    postings_init: &dyn Fn(&mut ByteSliceInput) -> Result<()>,
    lookup: &dyn Fn(i32) -> Option<IndexOptions>,
) -> Result<TermsMeta> {
    codec_util::check_footer(tmd)?;
    let mut input = ByteSliceInput::new(tmd);
    let version = codec_util::check_index_header(
        &mut input,
        TERMS_META_CODEC_NAME,
        VERSION_START,
        VERSION_CURRENT,
        Some(seg_id),
        suffix,
    )?;
    postings_init(&mut input)?;
    let num_fields = input.read_vint()?;
    if num_fields < 0 {
        return Err(CorruptIndex::msg(input.position(), format!("invalid numFields: {num_fields}")));
    }
    let mut fields: Vec<FieldTerms> = Vec::with_capacity(num_fields as usize);
    for _ in 0..num_fields {
        let field_number = input.read_vint()?;
        let num_terms = input.read_vlong()?;
        if num_terms <= 0 {
            return Err(CorruptIndex::msg(
                input.position(),
                format!("Illegal numTerms for field number: {field_number}"),
            ));
        }
        let root_code = read_bytes_ref(&mut input)?;
        let opts = lookup(field_number)
            .ok_or_else(|| CorruptIndex::msg(input.position(), format!("invalid field number: {field_number}")))?;
        let sum_total_term_freq = input.read_vlong()?;
        let sum_doc_freq = if opts == IndexOptions::Docs { sum_total_term_freq } else { input.read_vlong()? };
        let doc_count = input.read_vint()?;
        let min_term = read_bytes_ref(&mut input)?;
        let max_term = read_bytes_ref(&mut input)?;
        if doc_count < 0 || doc_count > max_doc {
            return Err(CorruptIndex::msg(
                input.position(),
                format!("invalid docCount: {doc_count} maxDoc: {max_doc}"),
            ));
        }
        if sum_doc_freq < doc_count as i64 {
            return Err(CorruptIndex::msg(
                input.position(),
                format!("invalid sumDocFreq: {sum_doc_freq} docCount: {doc_count}"),
            ));
        }
        if sum_total_term_freq < sum_doc_freq {
            return Err(CorruptIndex::msg(
                input.position(),
                format!("invalid sumTotalTermFreq: {sum_total_term_freq} sumDocFreq: {sum_doc_freq}"),
            ));
        }
        let index_start_fp = input.read_vlong()? as u64;
        // FieldReader: the root block's file pointer is its code's
        let root_block_fp =
            (read_vlong_output(&mut ByteSliceInput::new(&root_code), version)? as u64) >> OUTPUT_FLAGS_NUM_BITS;
        let index = crate::fst::read_metadata(&mut input)?;
        if fields.iter().any(|f| f.field_number == field_number) {
            return Err(CorruptIndex::msg(input.position(), format!("duplicate field: {field_number}")));
        }
        fields.push(FieldTerms {
            field_number,
            num_terms,
            root_code,
            root_block_fp,
            sum_total_term_freq,
            sum_doc_freq,
            doc_count,
            min_term,
            max_term,
            index_start_fp,
            index,
        });
    }
    let index_length = input.read_le_i64()?;
    let terms_length = input.read_le_i64()?;
    Ok(TermsMeta { version, fields, index_length, terms_length })
}

/// The .tim or .tip file (whole buffer): its header at the dictionary's
/// version, its footer, the length the metadata recorded
/// (CodecUtil.retrieveChecksum).
pub fn check_terms_file(file: &[u8], index: bool, meta: &TermsMeta, seg_id: &[u8; ID_LENGTH], suffix: &str) -> Result<()> {
    let (codec, length) = if index {
        (TERMS_INDEX_CODEC_NAME, meta.index_length)
    } else {
        (TERMS_CODEC_NAME, meta.terms_length)
    };
    codec_util::check_footer(file)?;
    if file.len() as i64 != length {
        return Err(CorruptIndex::msg(file.len(), format!("{codec} length {} instead of {length}", file.len())));
    }
    let mut input = ByteSliceInput::new(file);
    codec_util::check_index_header(&mut input, codec, meta.version, meta.version, Some(seg_id), suffix)?;
    Ok(())
}

/// The FST index of one field in the whole .tip buffer.
pub fn field_index<'a>(tip: &'a [u8], field: &FieldTerms) -> Result<&'a [u8]> {
    let start = field.index_start_fp as usize;
    let end = start + field.index.num_bytes as usize;
    tip.get(start..end).ok_or_else(|| CorruptIndex::msg(start, "FST index beyond the .tip file"))
}
