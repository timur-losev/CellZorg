// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/codec/postings/Lucene90BlockTreeTermsWriter.java
// Origin license: Apache-2.0 (the file's own header: Lucene's code with Elastic's modifications;
//   notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// The Lucene 9.0 BlockTree terms dictionary writer, the copy Elasticsearch
// keeps for its ES812 postings format: terms grouped into blocks of 25 to
// 48 entries sharing a prefix (floor blocks splitting larger ones), each
// block's suffixes (LZ4 or lowercase-ASCII compressed when it pays),
// statistics and postings metadata in .tim; an FST mapping block prefixes
// to their codes in .tip; per-field metadata in .tmd.
//
// JVM artifact: Java builds an FST for every block and enumerates it again
// into its parent's (BytesRefFSTEnum over the sub-index); the pairs that
// enumeration yields are the ones added, in the same order, so the blocks
// carry their index entries as lists and only a field's root FST is
// compiled (the one saved). Its page-size estimate only sizes Java's
// buffers.

use core_codec_lucene::codec_util::ID_LENGTH;
use core_codec_lucene::field_infos::IndexOptions;
use core_codec_lucene::fst::FstCompiler;
use core_codec_lucene::lucene90_terms::{
    TERMS_CODEC_NAME, TERMS_INDEX_CODEC_NAME, TERMS_META_CODEC_NAME, VERSION_CURRENT,
};
use core_codec_lucene::output::Output;
use core_codec_lucene::postings::IntBlockTermState;

pub const DEFAULT_MIN_BLOCK_SIZE: usize = 25;
pub const DEFAULT_MAX_BLOCK_SIZE: usize = 48;
pub const OUTPUT_FLAG_IS_FLOOR: u64 = 0x1;
pub const OUTPUT_FLAG_HAS_TERMS: u64 = 0x2;

/// PostingsWriterBase.encodeTerm: a term's metadata into its block's
/// metadata bytes; `absolute` for the first term of a block.
pub type EncodeTerm<'a> = dyn FnMut(&mut Output, &IntBlockTermState, bool) + 'a;

/// encodeOutput: a block's file pointer and flags.
fn encode_output(fp: u64, has_terms: bool, is_floor: bool) -> u64 {
    debug_assert!(fp < (1 << 62));
    (fp << 2) | if has_terms { OUTPUT_FLAG_HAS_TERMS } else { 0 } | if is_floor { OUTPUT_FLAG_IS_FLOOR } else { 0 }
}

/// writeMSBVLong: most significant bits first, so that outputs of nearby
/// blocks share prefixes in the FST.
pub fn write_msb_vlong(mut l: u64, out: &mut Output) {
    let bytes_needed = ((64 - l.leading_zeros() as i32 - 1) / 7 + 1) as u32;
    l <<= 64 - bytes_needed * 7;
    for _ in 1..bytes_needed {
        out.write_u8((((l >> 57) & 0x7F) | 0x80) as u8);
        l <<= 7;
    }
    out.write_u8(((l >> 57) & 0x7F) as u8);
}

/// An index entry: a block's prefix and its code.
type IndexEntries = Vec<(Vec<u8>, Vec<u8>)>;

struct PendingTerm {
    term: Vec<u8>,
    state: IntBlockTermState,
}

struct PendingBlock {
    prefix: Vec<u8>,
    fp: u64,
    has_terms: bool,
    is_floor: bool,
    floor_lead_byte: i32,
    /// the index entries of the sub-blocks, until this block's index takes them
    sub_indices: Option<Vec<IndexEntries>>,
    index: Option<IndexEntries>,
}

enum Pending {
    Term(PendingTerm),
    Block(PendingBlock),
}

/// The dictionary of one segment suffix: its three files.
pub struct BlockTreeTermsWriter {
    terms_out: Output,
    index_out: Output,
    meta_out: Output,
    fields: Vec<Output>,
}

impl BlockTreeTermsWriter {
    /// `postings_init`: the postings writer's own header in the metadata
    /// (PostingsWriterBase.init).
    pub fn new(seg_id: &[u8; ID_LENGTH], suffix: &str, postings_init: &dyn Fn(&mut Output)) -> Self {
        let mut terms_out = Output::new();
        terms_out.write_index_header(TERMS_CODEC_NAME, VERSION_CURRENT, seg_id, suffix);
        let mut index_out = Output::new();
        index_out.write_index_header(TERMS_INDEX_CODEC_NAME, VERSION_CURRENT, seg_id, suffix);
        let mut meta_out = Output::new();
        meta_out.write_index_header(TERMS_META_CODEC_NAME, VERSION_CURRENT, seg_id, suffix);
        postings_init(&mut meta_out);
        Self { terms_out, index_out, meta_out, fields: Vec::new() }
    }

    /// One field's terms (sorted, with their written postings' states) and
    /// the number of documents with any of them; nothing for a field
    /// without terms.
    pub fn write_field(
        &mut self,
        field_number: i32,
        index_options: IndexOptions,
        terms: Vec<(Vec<u8>, IntBlockTermState)>,
        doc_count: u32,
        encode_term: &mut EncodeTerm<'_>,
    ) {
        if terms.is_empty() {
            return;
        }
        let mut tw = TermsWriter {
            terms_out: &mut self.terms_out,
            has_freqs: index_options != IndexOptions::Docs,
            encode_term,
            pending: Vec::new(),
            prefix_starts: Vec::new(),
            last_term: Vec::new(),
            compression_hash_table: None,
        };
        let num_terms = terms.len() as u64;
        let mut sum_total_term_freq = 0i64;
        let mut sum_doc_freq = 0i64;
        let first_term = terms.first().map(|(t, _)| t.clone()).unwrap_or_default();
        let last_term = terms.last().map(|(t, _)| t.clone()).unwrap_or_default();
        for (term, state) in terms {
            sum_doc_freq += state.doc_freq as i64;
            sum_total_term_freq += state.total_term_freq;
            tw.push_term(&term);
            tw.pending.push(Pending::Term(PendingTerm { term, state }));
        }
        // finish
        tw.push_term(&[]);
        tw.push_term(&[]);
        let count = tw.pending.len();
        tw.write_blocks(0, count);
        debug_assert_eq!(tw.pending.len(), 1);
        let Some(Pending::Block(root)) = tw.pending.pop() else {
            unreachable!("the root is a block");
        };
        debug_assert!(root.prefix.is_empty());
        let mut compiler = FstCompiler::new(core_codec_lucene::fst::VERSION_CURRENT);
        for (input, output) in root.index.expect("the root's index") {
            compiler.add(&input, &output);
        }
        let fst = compiler.compile().expect("the root block is in its index");
        let root_code = fst.empty_output.clone().expect("the root prefix is empty");

        let mut meta = Output::new();
        meta.write_vint(field_number as u32);
        meta.write_vlong(num_terms);
        meta.write_vint(root_code.len() as u32);
        meta.write_bytes(&root_code);
        if index_options != IndexOptions::Docs {
            meta.write_vlong(sum_total_term_freq as u64);
        }
        meta.write_vlong(sum_doc_freq as u64);
        meta.write_vint(doc_count);
        meta.write_vint(first_term.len() as u32);
        meta.write_bytes(&first_term);
        meta.write_vint(last_term.len() as u32);
        meta.write_bytes(&last_term);
        meta.write_vlong(self.index_out.len());
        fst.save::<core_codec_lucene::fst::ByteSequenceOutputs>(&mut meta, &mut self.index_out);
        self.fields.push(meta);
    }

    /// close: the field metadata, the footers, the lengths of .tip and
    /// .tim. Returns (.tim, .tip, .tmd).
    pub fn finish(mut self) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        self.meta_out.write_vint(self.fields.len() as u32);
        for f in &self.fields {
            self.meta_out.write_bytes(&f.buf);
        }
        self.index_out.write_footer();
        self.meta_out.write_le_i64(self.index_out.len() as i64);
        self.terms_out.write_footer();
        self.meta_out.write_le_i64(self.terms_out.len() as i64);
        self.meta_out.write_footer();
        (self.terms_out.buf, self.index_out.buf, self.meta_out.buf)
    }
}

/// Lucene90BlockTreeTermsWriter.TermsWriter: one field.
struct TermsWriter<'a, 'e> {
    terms_out: &'a mut Output,
    has_freqs: bool,
    encode_term: &'a mut EncodeTerm<'e>,
    pending: Vec<Pending>,
    prefix_starts: Vec<usize>,
    last_term: Vec<u8>,
    /// created when first needed, kept for the field
    compression_hash_table: Option<core_codec_lucene::lz4::HighHashTable>,
}

impl TermsWriter<'_, '_> {
    /// pushTerm: closes the blocks of the prefixes the new term leaves.
    fn push_term(&mut self, text: &[u8]) {
        let prefix_length = self.last_term.iter().zip(text).take_while(|(a, b)| a == b).count();
        for i in (prefix_length..self.last_term.len()).rev() {
            let prefix_top_size = self.pending.len() - self.prefix_starts[i];
            if prefix_top_size >= DEFAULT_MIN_BLOCK_SIZE {
                self.write_blocks(i + 1, prefix_top_size);
                // Java's int goes negative when the blocks written reach
                // below this prefix's start; it is not read again before a
                // later term resets it
                self.prefix_starts[i] = self.prefix_starts[i].wrapping_sub(prefix_top_size - 1);
            }
        }
        if self.prefix_starts.len() < text.len() {
            self.prefix_starts.resize(text.len(), 0);
        }
        for i in prefix_length..text.len() {
            self.prefix_starts[i] = self.pending.len();
        }
        self.last_term = text.to_vec();
    }

    /// writeBlocks: the top `count` pending entries, sharing a prefix of
    /// `prefix_length`, become one block or a floor of blocks.
    fn write_blocks(&mut self, prefix_length: usize, count: usize) {
        debug_assert!(count > 0);
        let mut last_suffix_lead_label: i32 = -1;
        let mut has_terms = false;
        let mut has_sub_blocks = false;
        let start = self.pending.len() - count;
        let end = self.pending.len();
        let mut next_block_start = start;
        let mut next_floor_lead_label: i32 = -1;
        let mut new_blocks: Vec<PendingBlock> = Vec::new();
        for i in start..end {
            let suffix_lead_label = match &self.pending[i] {
                Pending::Term(t) => {
                    if t.term.len() == prefix_length {
                        -1
                    } else {
                        t.term[prefix_length] as i32
                    }
                }
                Pending::Block(b) => b.prefix[prefix_length] as i32,
            };
            if suffix_lead_label != last_suffix_lead_label {
                let items_in_block = i - next_block_start;
                if items_in_block >= DEFAULT_MIN_BLOCK_SIZE && end - next_block_start > DEFAULT_MAX_BLOCK_SIZE {
                    let is_floor = items_in_block < count;
                    new_blocks.push(self.write_block(
                        prefix_length,
                        is_floor,
                        next_floor_lead_label,
                        next_block_start,
                        i,
                        has_terms,
                        has_sub_blocks,
                    ));
                    has_terms = false;
                    has_sub_blocks = false;
                    next_floor_lead_label = suffix_lead_label;
                    next_block_start = i;
                }
                last_suffix_lead_label = suffix_lead_label;
            }
            match &self.pending[i] {
                Pending::Term(_) => has_terms = true,
                Pending::Block(_) => has_sub_blocks = true,
            }
        }
        if next_block_start < end {
            let items_in_block = end - next_block_start;
            let is_floor = items_in_block < count;
            new_blocks.push(self.write_block(
                prefix_length,
                is_floor,
                next_floor_lead_label,
                next_block_start,
                end,
                has_terms,
                has_sub_blocks,
            ));
        }
        debug_assert!(!new_blocks.is_empty());
        compile_index(&mut new_blocks);
        let first = new_blocks.swap_remove(0);
        self.pending.truncate(start);
        self.pending.push(Pending::Block(first));
    }

    #[allow(clippy::too_many_arguments)]
    fn write_block(
        &mut self,
        prefix_length: usize,
        is_floor: bool,
        floor_lead_label: i32,
        start: usize,
        end: usize,
        has_terms: bool,
        has_sub_blocks: bool,
    ) -> PendingBlock {
        debug_assert!(end > start);
        let start_fp = self.terms_out.len();
        let has_floor_lead_label = is_floor && floor_lead_label != -1;
        let mut prefix = self.last_term[..prefix_length].to_vec();
        let num_entries = end - start;
        let mut code = (num_entries as u32) << 1;
        if end == self.pending.len() {
            // last in floor
            code |= 1;
        }
        self.terms_out.write_vint(code);

        let is_leaf_block = !has_sub_blocks;
        let mut suffix_writer = Output::new();
        let mut suffix_lengths_writer = Output::new();
        let mut stats_writer = Output::new();
        let mut meta_writer = Output::new();
        let mut singleton_count = 0u32;
        let mut sub_indices: Vec<IndexEntries> = Vec::new();
        let mut absolute = true;
        // StatsWriter.finish
        let flush_singletons = |stats: &mut Output, singleton_count: &mut u32| {
            if *singleton_count > 0 {
                stats.write_vint(((*singleton_count - 1) << 1) | 1);
                *singleton_count = 0;
            }
        };
        for i in start..end {
            match &mut self.pending[i] {
                Pending::Term(term) => {
                    let suffix = term.term.len() - prefix_length;
                    if is_leaf_block {
                        suffix_lengths_writer.write_vint(suffix as u32);
                    } else {
                        suffix_lengths_writer.write_vint((suffix as u32) << 1);
                    }
                    suffix_writer.write_bytes(&term.term[prefix_length..]);
                    debug_assert!(floor_lead_label == -1 || term.term[prefix_length] as i32 >= floor_lead_label);
                    // StatsWriter.add
                    let df = term.state.doc_freq;
                    let ttf = term.state.total_term_freq;
                    if df == 1 && (!self.has_freqs || ttf == 1) {
                        singleton_count += 1;
                    } else {
                        flush_singletons(&mut stats_writer, &mut singleton_count);
                        stats_writer.write_vint((df as u32) << 1);
                        if self.has_freqs {
                            stats_writer.write_vlong((ttf - df as i64) as u64);
                        }
                    }
                    (self.encode_term)(&mut meta_writer, &term.state, absolute);
                    absolute = false;
                }
                Pending::Block(block) => {
                    debug_assert!(!is_leaf_block);
                    let suffix = block.prefix.len() - prefix_length;
                    debug_assert!(suffix > 0);
                    suffix_lengths_writer.write_vint(((suffix as u32) << 1) | 1);
                    suffix_writer.write_bytes(&block.prefix[prefix_length..]);
                    debug_assert!(block.fp < start_fp);
                    suffix_lengths_writer.write_vlong(start_fp - block.fp);
                    sub_indices.push(block.index.take().expect("a written block's index"));
                }
            }
        }
        flush_singletons(&mut stats_writer, &mut singleton_count);

        // suffix bytes: NO_COMPRESSION (0), LOWERCASE_ASCII (1) or LZ4 (2),
        // tried for blocks of more than 2 suffix bytes per entry under a
        // prefix longer than 2; LZ4 above 6 bytes per entry, kept when it
        // saves more than a quarter
        let suffix_len = suffix_writer.len();
        let mut compressed: Option<(u64, Vec<u8>)> = None;
        if suffix_len > 2 * num_entries as u64 && prefix_length > 2 {
            if suffix_len > 6 * num_entries as u64 {
                let ht = self.compression_hash_table.get_or_insert_with(core_codec_lucene::lz4::HighHashTable::new);
                let mut spare = Output::new();
                core_codec_lucene::lz4::compress(&suffix_writer.buf, 0, suffix_writer.buf.len(), &mut spare, ht);
                if spare.len() < suffix_len - (suffix_len >> 2) {
                    compressed = Some((2, spare.buf));
                }
            }
            if compressed.is_none() {
                if let Some(packed) = core_codec_lucene::lz4::lowercase_ascii_compress(&suffix_writer.buf) {
                    compressed = Some((1, packed));
                }
            }
        }
        let mut token = suffix_len << 3;
        if is_leaf_block {
            token |= 0x04;
        }
        match &compressed {
            Some((algorithm, bytes)) => {
                self.terms_out.write_vlong(token | algorithm);
                self.terms_out.write_bytes(bytes);
            }
            None => {
                self.terms_out.write_vlong(token);
                self.terms_out.write_bytes(&suffix_writer.buf);
            }
        }
        // the suffix lengths, one byte when they are all equal (vacuously
        // for a single byte)
        let lengths = &suffix_lengths_writer.buf;
        if lengths[1..].iter().all(|b| *b == lengths[0]) {
            self.terms_out.write_vint(((lengths.len() as u32) << 1) | 1);
            self.terms_out.write_u8(lengths[0]);
        } else {
            self.terms_out.write_vint((lengths.len() as u32) << 1);
            self.terms_out.write_bytes(lengths);
        }
        self.terms_out.write_vint(stats_writer.len() as u32);
        self.terms_out.write_bytes(&stats_writer.buf);
        self.terms_out.write_vint(meta_writer.len() as u32);
        self.terms_out.write_bytes(&meta_writer.buf);

        if has_floor_lead_label {
            prefix.push(floor_lead_label as u8);
        }
        PendingBlock {
            prefix,
            fp: start_fp,
            has_terms,
            is_floor,
            floor_lead_byte: floor_lead_label,
            sub_indices: (!is_leaf_block).then_some(sub_indices),
            index: None,
        }
    }
}

/// PendingBlock.compileIndex on the first of `blocks`: its prefix maps to
/// its code (and the floor blocks' lead bytes and pointers), followed by
/// the entries of every block's sub-blocks.
fn compile_index(blocks: &mut [PendingBlock]) {
    let first = &blocks[0];
    debug_assert!((first.is_floor && blocks.len() > 1) || (!first.is_floor && blocks.len() == 1));
    let mut scratch = Output::new();
    write_msb_vlong(encode_output(first.fp, first.has_terms, first.is_floor), &mut scratch);
    if first.is_floor {
        scratch.write_vint((blocks.len() - 1) as u32);
        for sub in &blocks[1..] {
            debug_assert!(sub.floor_lead_byte != -1);
            scratch.write_u8(sub.floor_lead_byte as u8);
            debug_assert!(sub.fp > first.fp);
            scratch.write_vlong(((sub.fp - first.fp) << 1) | sub.has_terms as u64);
        }
    }
    let mut entries: IndexEntries = vec![(first.prefix.clone(), scratch.buf)];
    for block in blocks.iter_mut() {
        if let Some(subs) = block.sub_indices.take() {
            for sub in subs {
                entries.extend(sub);
            }
        }
    }
    blocks[0].index = Some(entries);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn msb_vlongs() {
        let enc = |l: u64| {
            let mut o = Output::new();
            write_msb_vlong(l, &mut o);
            o.buf
        };
        assert_eq!(enc(0), vec![0]);
        assert_eq!(enc(0x7F), vec![0x7F]);
        assert_eq!(enc(0x80), vec![0x81, 0x00]);
        assert_eq!(enc(0x3FFF), vec![0xFF, 0x7F]);
        let mut input = core_codec_lucene::input::ByteSliceInput::new(&[0x81, 0x80, 0x05]);
        let mut o = Output::new();
        write_msb_vlong((1 << 14) | 5, &mut o);
        assert_eq!(o.buf, vec![0x81, 0x80, 0x05]);
        assert_eq!(core_codec_lucene::lucene90_terms::read_msb_vlong(&mut input).unwrap(), (1 << 14) | 5);
    }
}
