// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/codecs/lucene103/blocktree/
//   (Lucene103BlockTreeTermsReader, FieldReader, SegmentTermsEnumFrame)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Terms dictionary: .tmd (per-field metadata), .tim (term blocks).
// The .tip trie index is only needed for seek and is not read here;
// enumeration walks .tim blocks depth-first.

use crate::codec_util::{self, ID_LENGTH};
use crate::field_infos::{FieldInfo, IndexOptions};
use crate::input::ByteSliceInput;
use crate::postings::{decode_term, IntBlockTermState};
use crate::{CorruptIndex, Result};

pub const TERMS_CODEC_NAME: &str = "BlockTreeTermsDict";
pub const TERMS_META_CODEC_NAME: &str = "BlockTreeTermsMeta";
pub const POSTINGS_TERMS_CODEC: &str = "Lucene104PostingsWriterTerms";
pub const VERSION_START: i32 = 0;
pub const VERSION_CURRENT: i32 = 0;
pub const BLOCK_SIZE: i32 = 256;

#[derive(Debug)]
pub struct FieldTerms {
    pub field_number: i32,
    pub num_terms: i64,
    pub sum_total_term_freq: i64,
    pub sum_doc_freq: i64,
    pub doc_count: i32,
    pub min_term: Vec<u8>,
    pub max_term: Vec<u8>,
    pub index_start: u64,
    pub root_fp: u64,
    pub index_end: u64,
}

/// Parse a .tmd file (whole buffer). `lookup` resolves field number -> info.
pub fn read_terms_meta(
    tmd: &[u8],
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
    lookup: &dyn Fn(i32) -> Option<IndexOptions>,
) -> Result<Vec<FieldTerms>> {
    codec_util::check_footer(tmd)?;
    let mut input = ByteSliceInput::new(tmd);
    codec_util::check_index_header(
        &mut input,
        TERMS_META_CODEC_NAME,
        VERSION_START,
        VERSION_CURRENT,
        Some(seg_id),
        suffix,
    )?;
    // Lucene104PostingsReader.init: header + BLOCK_SIZE
    codec_util::check_index_header(
        &mut input,
        POSTINGS_TERMS_CODEC,
        VERSION_START,
        VERSION_CURRENT,
        Some(seg_id),
        suffix,
    )?;
    let block_size = input.read_vint()?;
    if block_size != BLOCK_SIZE {
        return Err(CorruptIndex::msg(input.position(), "unexpected postings BLOCK_SIZE"));
    }

    let num_fields = input.read_vint()?;
    let mut fields = Vec::with_capacity(num_fields.max(0) as usize);
    for _ in 0..num_fields {
        let field_number = input.read_vint()?;
        let num_terms = input.read_vlong()?;
        let sum_total_term_freq = input.read_vlong()?;
        let opts = lookup(field_number).ok_or_else(|| {
            CorruptIndex::msg(input.position(), format!("unknown field number {field_number}"))
        })?;
        let sum_doc_freq = if opts == IndexOptions::Docs {
            sum_total_term_freq
        } else {
            input.read_vlong()?
        };
        let doc_count = input.read_vint()?;
        let min_term = read_bytes_ref(&mut input)?;
        let max_term = read_bytes_ref(&mut input)?;
        let index_start = input.read_vlong()? as u64;
        let root_fp = input.read_vlong()? as u64;
        let index_end = input.read_vlong()? as u64;
        fields.push(FieldTerms {
            field_number,
            num_terms,
            sum_total_term_freq,
            sum_doc_freq,
            doc_count,
            min_term,
            max_term,
            index_start,
            root_fp,
            index_end,
        });
    }
    // trailing: indexLength, termsLength (LE i64) then footer
    Ok(fields)
}

fn read_bytes_ref(input: &mut ByteSliceInput) -> Result<Vec<u8>> {
    let len = input.read_vint()?;
    Ok(input.read_bytes(len.max(0) as usize)?.to_vec())
}

/// Decode the trie ROOT node in the .tip slice [index_start, index_end) and
/// return the root block file pointer into .tim.
/// (Ported from TrieReader.load/loadLeafNode/loadSingleChildNode/
/// loadMultiChildrenNode; only the root's output is needed for sequential
/// enumeration — full trie walking is seek-only machinery.)
pub fn trie_root_block_fp(tip: &[u8], field: &FieldTerms) -> Result<u64> {
    let start = field.index_start as usize;
    let end = field.index_end as usize;
    if end > tip.len() || start > end {
        return Err(CorruptIndex::msg(start, "trie slice out of range"));
    }
    let slice = &tip[start..end];
    let fp = field.root_fp as usize;

    let read_le_u64_at = |at: usize| -> u64 {
        let mut v = 0u64;
        for k in 0..8 {
            if at + k < slice.len() {
                v |= (slice[at + k] as u64) << (8 * k);
            }
        }
        v
    };
    const MASK: [u64; 8] = [
        0xFF,
        0xFFFF,
        0xFF_FFFF,
        0xFFFF_FFFF,
        0xFF_FFFF_FFFF,
        0xFFFF_FFFF_FFFF,
        0xFF_FFFF_FFFF_FFFF,
        0xFFFF_FFFF_FFFF_FFFF,
    ];

    let term_long = read_le_u64_at(fp);
    let term = term_long as u32;
    let sign = term & 0x03;
    match sign {
        0x00 => {
            // leaf: [1bit x][1bit floor][1bit terms][3bit fpBytes-1][2bit sign]
            let fp_bytes_minus1 = ((term >> 2) & 0x07) as usize;
            let output = if fp_bytes_minus1 <= 6 {
                (term_long >> 8) & MASK[fp_bytes_minus1]
            } else {
                read_le_u64_at(fp + 1)
            };
            Ok(output)
        }
        0x01 => {
            // single child WITH output
            let child_delta_bytes_minus1 = ((term >> 2) & 0x07) as usize;
            let encoded_bytes_minus1 = ((term >> 5) & 0x07) as usize;
            let offset = fp + child_delta_bytes_minus1 + 3;
            let encoded = read_le_u64_at(offset) & MASK[encoded_bytes_minus1];
            Ok(encoded >> 2)
        }
        0x02 => Err(CorruptIndex::msg(
            fp,
            "trie root has no output (single child without output): unsupported",
        )),
        _ => {
            // multi children; output present iff bit 0x20
            if term & 0x20 == 0 {
                return Err(CorruptIndex::msg(fp, "trie root has no output (multi children)"));
            }
            let encoded_bytes_minus1 = ((term >> 6) & 0x07) as usize;
            let l = if encoded_bytes_minus1 <= 4 {
                term_long >> 24
            } else {
                read_le_u64_at(fp + 3)
            };
            let encoded = l & MASK[encoded_bytes_minus1];
            Ok(encoded >> 2)
        }
    }
}

/// A fully decoded term from DFS enumeration.
#[derive(Debug)]
pub struct TermEntry {
    pub term: Vec<u8>,
    pub doc_freq: i32,
    pub total_term_freq: i64,
    pub state: IntBlockTermState,
}

/// A postings format's PostingsReaderBase.decodeTerm: reads the term's
/// metadata from its block's metadata bytes into the state (which carries
/// the term's statistics); `absolute` for the first term of a block.
pub type DecodeTerm = fn(&mut ByteSliceInput, &FieldInfo, &mut IntBlockTermState, bool) -> Result<()>;

/// Depth-first enumeration of all terms of one field, in sorted order.
/// `tim` is the WHOLE .tim virtual file (header included; fps are absolute);
/// `root_block_fp` comes from trie_root_block_fp over the .tip slice.
pub fn enumerate_terms(
    tim: &[u8],
    root_block_fp: u64,
    info: &FieldInfo,
    out: &mut Vec<TermEntry>,
) -> Result<()> {
    visit_block(tim, root_block_fp, &[], info, decode_term, out)
}

/// The same walk with another postings format's term metadata: the blocks
/// of the Lucene 9.0 BlockTree dictionary (SegmentTermsEnumFrame.loadBlock
/// and decodeMetaData of lucene90/blocktree) are laid out as these.
pub fn enumerate_terms_with(
    tim: &[u8],
    root_block_fp: u64,
    info: &FieldInfo,
    decode: DecodeTerm,
    out: &mut Vec<TermEntry>,
) -> Result<()> {
    visit_block(tim, root_block_fp, &[], info, decode, out)
}

fn visit_block(
    tim: &[u8],
    mut fp: u64,
    prefix: &[u8],
    info: &FieldInfo,
    decode: DecodeTerm,
    out: &mut Vec<TermEntry>,
) -> Result<()> {
    // floor chain: blocks follow each other until isLastInFloor
    loop {
        let mut input = ByteSliceInput::new(tim);
        input.seek(fp as usize)?;

        let code = input.read_vint()?;
        let ent_count = (code as u32 >> 1) as i32;
        let is_last_in_floor = code & 1 != 0;
        if ent_count <= 0 {
            return Err(CorruptIndex::msg(input.position(), "empty terms block"));
        }

        let code_l = input.read_vlong()?;
        let is_leaf = code_l & 0x04 != 0;
        let num_suffix_bytes = (code_l as u64 >> 3) as usize;
        let compression = code_l & 0x03;
        let suffix_bytes: Vec<u8> = match compression {
            0 => input.read_bytes(num_suffix_bytes)?.to_vec(),
            1 => {
                let mut out = Vec::new();
                crate::lz4::lowercase_ascii_decompress(&mut input, num_suffix_bytes, &mut out)?;
                out
            }
            2 => {
                let mut out = Vec::new();
                crate::lz4::decompress(&mut input, num_suffix_bytes, &mut out, 0)?;
                out
            }
            c => {
                return Err(CorruptIndex::msg(
                    input.position(),
                    format!("illegal suffix compression algorithm {c}"),
                ))
            }
        };

        let mut num_suffix_length_bytes = input.read_vint()?;
        let all_equal = num_suffix_length_bytes & 1 != 0;
        num_suffix_length_bytes >>= 1;
        let suffix_length_bytes: Vec<u8> = if all_equal {
            let b = input.read_u8()?;
            vec![b; num_suffix_length_bytes as usize]
        } else {
            input.read_bytes(num_suffix_length_bytes as usize)?.to_vec()
        };

        let stats_len = input.read_vint()?;
        let stat_bytes = input.read_bytes(stats_len as usize)?.to_vec();
        let meta_len = input.read_vint()?;
        let meta_bytes = input.read_bytes(meta_len as usize)?.to_vec();
        let fp_end = input.position() as u64;

        let mut suffixes = ByteSliceInput::new(&suffix_bytes);
        let mut suffix_lengths = ByteSliceInput::new(&suffix_length_bytes);
        let mut stats = ByteSliceInput::new(&stat_bytes);
        let mut meta = ByteSliceInput::new(&meta_bytes);

        let mut state = IntBlockTermState::default();
        let mut absolute = true; // metaDataUpto == 0 per loaded block
        let mut singleton_run = 0i32;

        for _ in 0..ent_count {
            let (suffix_len, is_sub_block, sub_code) = if is_leaf {
                (suffix_lengths.read_vint()?, false, 0)
            } else {
                let c = suffix_lengths.read_vint()?;
                if c & 1 == 0 {
                    ((c as u32 >> 1) as i32, false, 0)
                } else {
                    let len = (c as u32 >> 1) as i32;
                    let sub = suffix_lengths.read_vlong()?;
                    (len, true, sub)
                }
            };
            let suffix = suffixes.read_bytes(suffix_len.max(0) as usize)?;
            let mut term = Vec::with_capacity(prefix.len() + suffix.len());
            term.extend_from_slice(prefix);
            term.extend_from_slice(suffix);

            if is_sub_block {
                let sub_fp = fp - sub_code as u64;
                visit_block(tim, sub_fp, &term, info, decode, out)?;
            } else {
                // decodeStats
                let (doc_freq, total_term_freq) = if singleton_run > 0 {
                    singleton_run -= 1;
                    (1, 1)
                } else {
                    let token = stats.read_vint()?;
                    if token & 1 == 1 {
                        singleton_run = (token as u32 >> 1) as i32;
                        (1, 1)
                    } else {
                        let df = (token as u32 >> 1) as i32;
                        let ttf = if info.index_options == IndexOptions::Docs {
                            df as i64
                        } else {
                            df as i64 + stats.read_vlong()?
                        };
                        (df, ttf)
                    }
                };
                state.doc_freq = doc_freq;
                state.total_term_freq = total_term_freq;
                decode(&mut meta, info, &mut state, absolute)?;
                absolute = false;
                out.push(TermEntry {
                    term,
                    doc_freq,
                    total_term_freq,
                    state: state.clone(),
                });
            }
        }

        if is_last_in_floor {
            return Ok(());
        }
        fp = fp_end; // next floor block is adjacent
    }
}
