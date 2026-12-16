// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/codecs/lucene90/Lucene90CompoundReader.java
//   lucene/core/src/java/org/apache/lucene/codecs/lucene90/Lucene90CompoundFormat.java (write)
//   lucene/core/src/java/org/apache/lucene/util/PriorityQueue.java (add/pop/upHeap/downHeap)
//   lucene/core/src/java/org/apache/lucene/index/IndexFileNames.java (stripSegmentName)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// .cfe lists virtual files as (suffix-id, offset, length) into the .cfs blob.
// Writing packs the segment's files in ascending size order, each aligned to
// 64 bytes. Lucene pops them from a binary heap filled in SegmentInfo.files()
// (HashSet) iteration order, so equal-sized files come out in an order set
// by the heap mechanics; the heap is ported as is to reproduce it.

use std::collections::BTreeMap;

use crate::codec_util::{self, ID_LENGTH};
use crate::input::ByteSliceInput;
use crate::Result;

pub const ENTRY_CODEC: &str = "Lucene90CompoundEntries";
pub const DATA_CODEC: &str = "Lucene90CompoundData";
const ALIGNMENT_BYTES: u64 = 64;
pub const VERSION_START: i32 = 0;
pub const VERSION_CURRENT: i32 = 0;

#[derive(Debug, Clone, Copy)]
pub struct FileEntry {
    pub offset: u64,
    pub length: u64,
}

/// Parse a .cfe file. Keys are the file-name part after the segment name,
/// e.g. ".fnm" (Lucene stores IndexFileNames.stripSegmentName(name)).
pub fn read_entries(cfe: &[u8], segment_id: &[u8; ID_LENGTH]) -> Result<BTreeMap<String, FileEntry>> {
    codec_util::check_footer(cfe)?;
    let mut input = ByteSliceInput::new(cfe);
    codec_util::check_index_header(
        &mut input,
        ENTRY_CODEC,
        VERSION_START,
        VERSION_CURRENT,
        Some(segment_id),
        "",
    )?;
    let num = input.read_vint()?;
    let mut map = BTreeMap::new();
    for _ in 0..num {
        let id = input.read_string()?;
        let offset = input.read_le_i64()? as u64;
        let length = input.read_le_i64()? as u64;
        map.insert(id, FileEntry { offset, length });
    }
    Ok(map)
}

/// IndexFileNames.stripSegmentName: drop the segment name, keeping what
/// follows the first '_' after position 0 (or the first '.').
pub fn strip_segment_name(file: &str) -> &str {
    let idx = file[1..].find('_').map(|i| i + 1).or_else(|| file.find('.'));
    match idx {
        Some(i) => &file[i..],
        None => file,
    }
}

/// Lucene's PriorityQueue (1-based binary heap) ordered by file length;
/// returns the pop order of `lengths` added in the given order.
fn size_queue_order(lengths: &[u64]) -> Vec<usize> {
    let less = |a: usize, b: usize| lengths[a] < lengths[b];
    let mut heap: Vec<usize> = vec![usize::MAX]; // slot 0 unused
    for idx in 0..lengths.len() {
        // add + upHeap
        heap.push(idx);
        let mut i = heap.len() - 1;
        let node = heap[i];
        let mut j = i >> 1;
        while j > 0 && less(node, heap[j]) {
            heap[i] = heap[j];
            i = j;
            j >>= 1;
        }
        heap[i] = node;
    }
    let mut out = Vec::with_capacity(lengths.len());
    while heap.len() > 1 {
        // pop + downHeap
        out.push(heap[1]);
        let last = heap.pop().expect("non-empty");
        let size = heap.len() - 1;
        if size == 0 {
            break;
        }
        heap[1] = last;
        let mut i = 1usize;
        let node = heap[i];
        let mut j = i << 1;
        let mut k = j + 1;
        if k <= size && less(heap[k], heap[j]) {
            j = k;
        }
        while j <= size && less(heap[j], node) {
            heap[i] = heap[j];
            i = j;
            j = i << 1;
            k = j + 1;
            if k <= size && less(heap[k], heap[j]) {
                j = k;
            }
        }
        heap[i] = node;
    }
    out
}

/// Lucene90CompoundFormat.write: pack `files` — complete files (header to
/// footer) in SegmentInfo.files() iteration order — into (.cfs, .cfe).
/// A copied file keeps its own header and footer bytes: Lucene copies the
/// header after checking its segment id, then re-emits the footer with the
/// file's own checksum, which reproduces the original footer.
pub fn write_compound(seg_id: &[u8; ID_LENGTH], files: &[(String, Vec<u8>)]) -> Result<(Vec<u8>, Vec<u8>)> {
    let mut data = crate::output::Output::new();
    let mut entries = crate::output::Output::new();
    data.write_index_header(DATA_CODEC, VERSION_CURRENT, seg_id, "");
    entries.write_index_header(ENTRY_CODEC, VERSION_CURRENT, seg_id, "");
    entries.write_vint(files.len() as u32);
    let lengths: Vec<u64> = files.iter().map(|(_, b)| b.len() as u64).collect();
    for idx in size_queue_order(&lengths) {
        let (name, bytes) = &files[idx];
        // verifyAndCopyIndexHeader: the embedded id must be this segment's
        let id = codec_util::read_index_header_id(bytes)?;
        if &id != seg_id {
            return Err(crate::CorruptIndex::msg(0, format!("file {name} belongs to another segment")));
        }
        codec_util::check_footer(bytes)?;
        let pad = data.len().next_multiple_of(ALIGNMENT_BYTES) - data.len();
        for _ in 0..pad {
            data.write_u8(0);
        }
        let start = data.len();
        data.write_bytes(bytes);
        entries.write_string(strip_segment_name(name));
        entries.write_le_i64(start as i64);
        entries.write_le_i64(bytes.len() as i64);
    }
    data.write_footer();
    entries.write_footer();
    Ok((data.buf, entries.buf))
}

#[cfg(test)]
mod write_tests {
    use super::*;

    #[test]
    fn strip_and_heap_order() {
        assert_eq!(strip_segment_name("_0_Lucene104_0.doc"), "_Lucene104_0.doc");
        assert_eq!(strip_segment_name("_0.fnm"), ".fnm");
        assert_eq!(strip_segment_name("_12_0.tim"), "_0.tim");
        // ascending sizes; equal sizes pop in heap order, not insertion order
        let order = size_queue_order(&[5, 3, 3, 1, 3]);
        assert_eq!(order, vec![3, 4, 1, 2, 0]);
    }
}
