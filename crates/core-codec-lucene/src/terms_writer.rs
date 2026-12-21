// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/codecs/lucene103/blocktree/TrieBuilder.java
//   lucene/core/src/java/org/apache/lucene/codecs/lucene103/blocktree/Lucene103BlockTreeTermsWriter.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Write side of the BlockTree terms dictionary: the pending-stack block
// writer (min 25 / max 48 items, floor splitting, sub-block entries) and the
// trie index builder (frontier save: children frozen before parents; leaf /
// single-child / multi-children node encodings with BITS / ARRAY /
// REVERSE_ARRAY child strategies).
//
// JVM artifact note: Java accumulates entries in a prefix-coded byte buffer
// to save heap; the on-disk contract is only the freezeNode encoding, so this
// port keeps a plain sorted Vec of (key, output).
// Suffix compression follows Lucene's heuristic exactly (LZ4 with one
// HighCompressionHashTable per field, else lowercase-ASCII), since the choice
// and the compressed bytes are part of the files ES writes.

use crate::output::Output;
use crate::postings::IntBlockTermState;

pub const MIN_ITEMS_IN_BLOCK: usize = 25;
pub const MAX_ITEMS_IN_BLOCK: usize = 48;

// ---------------- TrieBuilder ----------------

#[derive(Debug, Clone)]
pub struct TrieOutput {
    pub fp: u64,
    pub has_terms: bool,
    pub floor_data: Option<Vec<u8>>,
}

pub struct TrieBuilder {
    /// sorted (key, output); an empty key sorts first
    entries: Vec<(Vec<u8>, TrieOutput)>,
}

impl TrieBuilder {
    pub fn new(key: &[u8], output: TrieOutput) -> Self {
        Self { entries: vec![(key.to_vec(), output)] }
    }

    pub fn append(&mut self, other: TrieBuilder) {
        debug_assert!(
            self.entries.last().map(|(k, _)| k.as_slice()) < other.entries.first().map(|(k, _)| k.as_slice()),
            "trie entries must stay sorted"
        );
        self.entries.extend(other.entries);
    }

    /// TrieBuilder.save: vlong indexStart, vlong rootFP (relative), 8 pad
    /// bytes for reader over-reads, vlong indexEnd.
    pub fn save(&self, meta: &mut Output, index: &mut Output) {
        meta.write_vlong(index.len());
        meta.write_vlong(self.save_nodes(index));
        index.write_le_i64(0);
        meta.write_vlong(index.len());
    }

    /// Frontier save: walk sorted keys; when the shared prefix shrinks,
    /// freeze (encode) the abandoned deeper nodes bottom-up. Returns the
    /// root node position relative to the trie start.
    fn save_nodes(&self, index: &mut Output) -> u64 {
        #[derive(Default)]
        struct FrontierNode {
            output: Option<TrieOutput>,
            child_labels: Vec<u8>,
            child_fps: Vec<u64>,
        }
        let max_depth = self.entries.iter().map(|(k, _)| k.len()).max().unwrap_or(0);
        let start_fp = index.len();
        let mut frontier: Vec<FrontierNode> = (0..=max_depth).map(|_| FrontierNode::default()).collect();

        let freeze_node = |node: &mut FrontierNode, index: &mut Output| -> u64 {
            let bottom_fp = index.len() - start_fp;
            let children = node.child_labels.len();
            if children == 0 {
                let output = node.output.as_ref().expect("leaf nodes have output");
                let fp_bytes = bytes_required_vlong(output.fp);
                let header = 0x00
                    | ((fp_bytes - 1) << 2)
                    | if output.has_terms { 0x20 } else { 0 }
                    | if output.floor_data.is_some() { 0x40 } else { 0 };
                index.write_u8(header as u8);
                write_long_n_bytes(output.fp, fp_bytes, index);
                if let Some(fd) = &output.floor_data {
                    index.write_bytes(fd);
                }
            } else if children == 1 {
                let child_delta = bottom_fp - node.child_fps[0];
                let child_fp_bytes = bytes_required_vlong(child_delta);
                let (sign, encoded_bytes) = match &node.output {
                    Some(o) => (0x01i32, bytes_required_vlong(encode_fp(o)) as i32),
                    None => (0x02i32, 0),
                };
                // Contract quirk: without an output Java computes
                // (0 - 1) << 5, so the top three header bits come out set
                // (0xE0); readers ignore them for this sign, but they are on disk.
                let header =
                    sign | ((child_fp_bytes as i32 - 1) << 2) | ((encoded_bytes - 1) << 5);
                index.write_u8(header as u8);
                index.write_u8(node.child_labels[0]);
                write_long_n_bytes(child_delta, child_fp_bytes, index);
                if let Some(o) = &node.output {
                    write_long_n_bytes(encode_fp(o), encoded_bytes as usize, index);
                    if let Some(fd) = &o.floor_data {
                        index.write_bytes(fd);
                    }
                }
            } else {
                let min_label = node.child_labels[0] as usize;
                let max_label = *node.child_labels.last().expect("children") as usize;
                let (strategy, strategy_bytes) = choose_strategy(min_label, max_label, children);
                if std::env::var_os("CODEC_DEBUG").is_some() {
                    eprintln!("trie multi-node: children={children} strategy={strategy} (0=REV_ARRAY 1=ARRAY 2=BITS)");
                }
                let children_fp_bytes = bytes_required_vlong(bottom_fp - node.child_fps[0]);
                let encoded_bytes = match &node.output {
                    Some(o) => bytes_required_vlong(encode_fp(o)),
                    None => 1,
                };
                let header: u64 = 0x03
                    | (((children_fp_bytes - 1) as u64) << 2)
                    | ((node.output.is_some() as u64) << 5)
                    | (((encoded_bytes - 1) as u64) << 6)
                    | ((strategy as u64) << 9)
                    | (((strategy_bytes - 1) as u64) << 11)
                    | ((min_label as u64) << 16);
                write_long_n_bytes(header, 3, index);
                if let Some(o) = &node.output {
                    write_long_n_bytes(encode_fp(o), encoded_bytes as usize, index);
                    if o.floor_data.is_some() {
                        index.write_u8((children - 1) as u8);
                    }
                }
                save_strategy(strategy, &node.child_labels, strategy_bytes, index);
                for fp in &node.child_fps {
                    write_long_n_bytes(bottom_fp - fp, children_fp_bytes, index);
                }
                if let Some(o) = &node.output {
                    if let Some(fd) = &o.floor_data {
                        index.write_bytes(fd);
                    }
                }
            }
            node.output = None;
            node.child_labels.clear();
            node.child_fps.clear();
            bottom_fp
        };

        let mut prev_key: Vec<u8> = Vec::new();
        for (key, output) in &self.entries {
            if key.is_empty() {
                frontier[0].output = Some(output.clone());
                continue;
            }
            let prefix_len = prev_key
                .iter()
                .zip(key.iter())
                .take_while(|(a, b)| a == b)
                .count();
            // freeze abandoned suffix nodes, deepest first
            for d in ((prefix_len + 1)..=prev_key.len()).rev() {
                let fp = {
                    let node = &mut frontier[d];
                    freeze_node(node, index)
                };
                frontier[d - 1].child_labels.push(prev_key[d - 1]);
                frontier[d - 1].child_fps.push(fp);
            }
            frontier[key.len()].output = Some(output.clone());
            prev_key = key.clone();
        }
        for d in (1..=prev_key.len()).rev() {
            let fp = {
                let node = &mut frontier[d];
                freeze_node(node, index)
            };
            frontier[d - 1].child_labels.push(prev_key[d - 1]);
            frontier[d - 1].child_fps.push(fp);
        }
        freeze_node(&mut frontier[0], index)
    }
}

fn encode_fp(o: &TrieOutput) -> u64 {
    (o.fp << 2)
        | if o.has_terms { 0x02 } else { 0 }
        | if o.floor_data.is_some() { 0x01 } else { 0 }
}

fn bytes_required_vlong(v: u64) -> usize {
    8 - ((v | 1).leading_zeros() as usize >> 3)
}

fn write_long_n_bytes(mut v: u64, n: usize, out: &mut Output) {
    for _ in 0..n {
        out.write_u8(v as u8);
        v >>= 8;
    }
    debug_assert_eq!(v, 0, "value does not fit in {n} bytes");
}

/// ChildSaveStrategy codes: REVERSE_ARRAY=0, ARRAY=1, BITS=2.
/// Priority order for ties: BITS, ARRAY, REVERSE_ARRAY (strictly-less wins).
fn choose_strategy(min_label: usize, max_label: usize, label_cnt: usize) -> (u8, usize) {
    let byte_distance = max_label - min_label + 1;
    let bits = (byte_distance + 7) >> 3;
    let array = label_cnt - 1;
    let reverse = byte_distance - label_cnt + 1;
    let mut best = (2u8, bits);
    if array < best.1 {
        best = (1, array);
    }
    if reverse < best.1 {
        best = (0, reverse);
    }
    best
}

fn save_strategy(code: u8, labels: &[u8], strategy_bytes: usize, out: &mut Output) {
    let before = out.len();
    match code {
        2 => {
            // BITS: presence bitmap over [minLabel, maxLabel]
            let mut presence: u8 = 1;
            let mut presence_index = 0i32;
            let mut previous = labels[0] as i32;
            for &l in &labels[1..] {
                let label = l as i32;
                presence_index += label - previous;
                while presence_index >= 8 {
                    out.write_u8(presence);
                    presence = 0;
                    presence_index -= 8;
                }
                presence |= 1 << presence_index;
                previous = label;
            }
            out.write_u8(presence);
        }
        1 => {
            // ARRAY: labels after the first
            for &l in &labels[1..] {
                out.write_u8(l);
            }
        }
        _ => {
            // REVERSE_ARRAY: max label, then the ABSENT labels in (min, max)
            out.write_u8(*labels.last().expect("labels"));
            let mut last = labels[0] as i32;
            for &l in &labels[1..] {
                let label = l as i32;
                last += 1;
                while last < label {
                    out.write_u8(last as u8);
                    last += 1;
                }
            }
        }
    }
    debug_assert_eq!((out.len() - before) as usize, strategy_bytes, "strategy byte count");
}

// ---------------- BlockTree terms writer ----------------

pub struct TermEntryIn {
    pub term: Vec<u8>,
    pub state: IntBlockTermState,
}

enum Pending {
    Term(TermEntryIn),
    Block(PendingBlock),
}

struct PendingBlock {
    prefix: Vec<u8>,
    fp: u64,
    has_terms: bool,
    is_floor: bool,
    floor_lead: i32,
    sub_indices: Vec<TrieBuilder>,
    index: Option<TrieBuilder>,
}

pub struct TermsWriter<'a> {
    tim: &'a mut Output,
    opts: crate::postings_writer::IndexOpts,
    pending: Vec<Pending>,
    prefix_starts: Vec<usize>,
    last_term: Vec<u8>,
    /// TermsWriter.compressionHashTable: created lazily, kept for the field
    compression_hash_table: Option<crate::lz4::HighHashTable>,
    /// FieldInfo.hasPayloads
    payloads: bool,
}

impl<'a> TermsWriter<'a> {
    pub fn new(tim: &'a mut Output, opts: crate::postings_writer::IndexOpts) -> Self {
        Self {
            tim,
            opts,
            pending: Vec::new(),
            prefix_starts: Vec::new(),
            last_term: Vec::new(),
            compression_hash_table: None,
            payloads: false,
        }
    }

    /// A field storing payloads: its terms carry a .pay pointer.
    pub fn with_payloads(mut self, payloads: bool) -> Self {
        self.payloads = payloads;
        self
    }

    /// Terms must arrive in sorted order.
    pub fn write_term(&mut self, term: Vec<u8>, state: IntBlockTermState) {
        self.push_term(&term.clone());
        self.pending.push(Pending::Term(TermEntryIn { term, state }));
    }

    fn push_term(&mut self, text: &[u8]) {
        let prefix_length = self
            .last_term
            .iter()
            .zip(text.iter())
            .take_while(|(a, b)| a == b)
            .count();
        // close the abandoned suffix
        for i in (prefix_length..self.last_term.len()).rev() {
            let prefix_top_size = self.pending.len() - self.prefix_starts[i];
            if prefix_top_size >= MIN_ITEMS_IN_BLOCK {
                self.write_blocks(i + 1, prefix_top_size);
                // Lucene's int goes negative here when the blocks written
                // reach below this prefix's start; the entry is not read
                // again before a later term resets it, so it wraps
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

    /// Close the field: returns the root TrieBuilder.
    pub fn finish(mut self) -> TrieBuilder {
        self.push_term(&[]);
        self.push_term(&[]);
        let count = self.pending.len();
        self.write_blocks(0, count);
        assert_eq!(self.pending.len(), 1, "one root block expected");
        match self.pending.pop().expect("root") {
            Pending::Block(b) => b.index.expect("root index compiled"),
            Pending::Term(_) => unreachable!("root must be a block"),
        }
    }

    fn write_blocks(&mut self, prefix_length: usize, count: usize) {
        let start = self.pending.len() - count;
        let end = self.pending.len();

        let mut new_blocks: Vec<PendingBlock> = Vec::new();
        let mut last_suffix_lead: i32 = -2; // -1 is a valid value (term == prefix)
        let mut has_terms = false;
        let mut has_sub_blocks = false;
        let mut next_block_start = start;
        let mut next_floor_lead: i32 = -1;

        for i in start..end {
            let suffix_lead: i32 = match &self.pending[i] {
                Pending::Term(t) => {
                    if t.term.len() == prefix_length {
                        -1
                    } else {
                        t.term[prefix_length] as i32
                    }
                }
                Pending::Block(b) => b.prefix[prefix_length] as i32,
            };
            if suffix_lead != last_suffix_lead {
                let items_in_block = i - next_block_start;
                if items_in_block >= MIN_ITEMS_IN_BLOCK && end - next_block_start > MAX_ITEMS_IN_BLOCK {
                    let is_floor = items_in_block < count;
                    let blk = self.write_block(
                        prefix_length, is_floor, next_floor_lead, next_block_start, i,
                        has_terms, has_sub_blocks,
                    );
                    new_blocks.push(blk);
                    has_terms = false;
                    has_sub_blocks = false;
                    next_floor_lead = suffix_lead;
                    next_block_start = i;
                }
                last_suffix_lead = suffix_lead;
            }
            match &self.pending[i] {
                Pending::Term(_) => has_terms = true,
                Pending::Block(_) => has_sub_blocks = true,
            }
        }
        if next_block_start < end {
            let items_in_block = end - next_block_start;
            let is_floor = items_in_block < count;
            let blk = self.write_block(
                prefix_length, is_floor, next_floor_lead, next_block_start, end,
                has_terms, has_sub_blocks,
            );
            new_blocks.push(blk);
        }

        // compileIndex on the first block
        let mut first = new_blocks.remove(0);
        let mut floor_data = None;
        if first.is_floor {
            let mut fd = Output::new();
            fd.write_vint(new_blocks.len() as u32);
            for sub in &new_blocks {
                debug_assert!(sub.floor_lead != -1);
                fd.write_u8(sub.floor_lead as u8);
                fd.write_vlong((sub.fp - first.fp) << 1 | sub.has_terms as u64);
            }
            floor_data = Some(fd.buf);
        }
        let mut trie = TrieBuilder::new(
            &first.prefix[..first.prefix.len() - usize::from(first.is_floor && first.floor_lead != -1)],
            TrieOutput { fp: first.fp, has_terms: first.has_terms, floor_data },
        );
        for sub in std::mem::take(&mut first.sub_indices) {
            trie.append(sub);
        }
        for mut b in new_blocks {
            for sub in std::mem::take(&mut b.sub_indices) {
                trie.append(sub);
            }
        }
        first.index = Some(trie);

        self.pending.truncate(start);
        self.pending.push(Pending::Block(first));
    }

    fn write_block(
        &mut self,
        prefix_length: usize,
        is_floor: bool,
        floor_lead_label: i32,
        start: usize,
        end: usize,
        _has_terms_flag: bool,
        has_sub_blocks: bool,
    ) -> PendingBlock {
        let start_fp = self.tim.len();
        let has_floor_lead = is_floor && floor_lead_label != -1;
        let mut prefix = self.last_term[..prefix_length].to_vec();

        let num_entries = end - start;
        let mut code = (num_entries as u32) << 1;
        if end == self.pending.len() {
            code |= 1; // isLastInFloor
        }
        self.tim.write_vint(code);

        let is_leaf = !has_sub_blocks;
        let mut suffixes = Output::new();
        let mut suffix_lengths = Output::new();
        let mut stats = Output::new();
        let mut meta = Output::new();
        let mut singleton_count = 0u32;
        let mut block_has_terms = false;
        let mut sub_indices: Vec<TrieBuilder> = Vec::new();

        let mut absolute = true;
        let mut last_doc_fp = 0u64;
        let mut last_pos_fp = 0u64;
        let mut last_pay_fp = 0u64;
        let mut last_singleton: i32 = -1;
        let flush_singletons = |stats: &mut Output, singleton_count: &mut u32| {
            if *singleton_count > 0 {
                stats.write_vint(((*singleton_count - 1) << 1) | 1);
                *singleton_count = 0;
            }
        };
        for i in start..end {
            match &self.pending[i] {
                Pending::Term(t) => {
                    block_has_terms = true;
                    let suffix = t.term.len() - prefix_length;
                    if is_leaf {
                        suffix_lengths.write_vint(suffix as u32);
                    } else {
                        suffix_lengths.write_vint((suffix as u32) << 1);
                    }
                    suffixes.write_bytes(&t.term[prefix_length..]);
                    // StatsWriter
                    let docs_only = self.opts == crate::postings_writer::IndexOpts::Docs;
                    let has_pos = self.opts >= crate::postings_writer::IndexOpts::Positions;
                    let has_offsets = self.opts == crate::postings_writer::IndexOpts::Offsets || self.payloads;
                    let df = t.state.doc_freq;
                    let ttf = t.state.total_term_freq;
                    if df == 1 && (docs_only || ttf == 1) {
                        singleton_count += 1;
                    } else {
                        flush_singletons(&mut stats, &mut singleton_count);
                        stats.write_vint((df as u32) << 1);
                        if !docs_only {
                            stats.write_vlong((ttf - df as i64) as u64);
                        }
                    }
                    // Lucene104PostingsWriter.encodeTerm
                    if absolute {
                        last_doc_fp = 0;
                        last_pos_fp = 0;
                        last_pay_fp = 0;
                        last_singleton = -1;
                    }
                    let fp = t.state.doc_start_fp as u64;
                    let singleton = t.state.singleton_doc_id;
                    if last_singleton != -1 && singleton != -1 && fp == last_doc_fp {
                        // runs of rare terms (IDs): the .doc pointer does not
                        // move, so encode the singleton doc delta instead
                        let delta = singleton as i64 - last_singleton as i64;
                        let zz = ((delta << 1) ^ (delta >> 63)) as u64;
                        meta.write_vlong((zz << 1) | 1);
                    } else {
                        meta.write_vlong((fp - last_doc_fp) << 1);
                        if singleton != -1 {
                            meta.write_vint(singleton as u32);
                        }
                    }
                    last_doc_fp = fp;
                    last_singleton = singleton;
                    if has_pos {
                        let pfp = t.state.pos_start_fp as u64;
                        meta.write_vlong(pfp - last_pos_fp);
                        last_pos_fp = pfp;
                        if has_offsets {
                            let pay = t.state.pay_start_fp as u64;
                            meta.write_vlong(pay - last_pay_fp);
                            last_pay_fp = pay;
                        }
                        if ttf > 256 {
                            meta.write_vlong(t.state.last_pos_block_offset as u64);
                        }
                    }
                    absolute = false;
                }
                Pending::Block(b) => {
                    let suffix = b.prefix.len() - prefix_length;
                    debug_assert!(suffix > 0);
                    suffix_lengths.write_vint(((suffix as u32) << 1) | 1);
                    suffixes.write_bytes(&b.prefix[prefix_length..]);
                    suffix_lengths.write_vlong(start_fp - b.fp);
                }
            }
        }
        flush_singletons(&mut stats, &mut singleton_count);
        // collect sub-indices (second pass to appease the borrow above)
        for i in start..end {
            if let Pending::Block(b) = &mut self.pending[i] {
                sub_indices.append(&mut b.sub_indices);
                if let Some(ix) = b.index.take() {
                    sub_indices.push(ix);
                }
            }
        }

        // suffix bytes: NO_COMPRESSION (0), LOWERCASE_ASCII (1) or LZ4 (2).
        // Only blocks averaging > 2 suffix bytes per entry with a prefix
        // longer than 2 are tried; LZ4 only above 6 bytes per entry, and is
        // kept when it saves more than 25%.
        let suffix_len = suffixes.len();
        let mut compressed: Option<(u64, Vec<u8>)> = None;
        if suffix_len > 2 * num_entries as u64 && prefix_length > 2 {
            if suffix_len > 6 * num_entries as u64 {
                let ht = self
                    .compression_hash_table
                    .get_or_insert_with(crate::lz4::HighHashTable::new);
                let mut spare = Output::new();
                crate::lz4::compress(&suffixes.buf, 0, suffixes.buf.len(), &mut spare, ht);
                if spare.len() < suffix_len - (suffix_len >> 2) {
                    compressed = Some((2, spare.buf));
                }
            }
            if compressed.is_none() {
                if let Some(packed) = crate::lz4::lowercase_ascii_compress(&suffixes.buf) {
                    compressed = Some((1, packed));
                }
            }
        }
        let mut token = (suffix_len << 3) | if is_leaf { 0x04 } else { 0 };
        match &compressed {
            Some((code, bytes)) => {
                token |= code;
                self.tim.write_vlong(token);
                self.tim.write_bytes(bytes);
            }
            None => {
                self.tim.write_vlong(token);
                self.tim.write_bytes(&suffixes.buf);
            }
        }
        // suffix lengths with allEqual optimization (vacuously true for a
        // single byte, as in Java)
        let sl = &suffix_lengths.buf;
        if sl[1..].iter().all(|b| *b == sl[0]) {
            self.tim.write_vint(((sl.len() as u32) << 1) | 1);
            self.tim.write_u8(sl[0]);
        } else {
            self.tim.write_vint((sl.len() as u32) << 1);
            self.tim.write_bytes(sl);
        }
        self.tim.write_vint(stats.len() as u32);
        self.tim.write_bytes(&stats.buf);
        self.tim.write_vint(meta.len() as u32);
        self.tim.write_bytes(&meta.buf);

        if has_floor_lead {
            prefix.push(floor_lead_label as u8);
        }
        PendingBlock {
            prefix,
            fp: start_fp,
            has_terms: block_has_terms,
            is_floor,
            floor_lead: floor_lead_label,
            sub_indices,
            index: None,
        }
    }
}
