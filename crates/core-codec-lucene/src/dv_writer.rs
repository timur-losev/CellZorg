// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/codecs/lucene90/Lucene90DocValuesConsumer.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Doc values writing (Lucene90): dense NUMERIC fields and single-valued
// SORTED / SORTED_SET fields (ordinals + LZ4-block terms dictionary + reverse
// index). Writer-side freedoms taken (all reader-legal): no gcd compression,
// no value table, no multi-block values, literal-only LZ4 streams, and sparse
// fields are an explicit panic until IndexedDISI writing lands.

use crate::output::{self, Output};

pub const DIRECT_MONOTONIC_BLOCK_SHIFT: u32 = 16;
const TERMS_DICT_BLOCK_SHIFT: u64 = 6; // 64-term blocks
const REVERSE_INDEX_SHIFT: u64 = 10; // every 1024 terms

/// Dense NUMERIC field: one value for every doc in [0, max_doc).
/// Emits the NumericEntry meta and the packed values into data.
pub fn write_numeric_dense(meta: &mut Output, data: &mut Output, values: &[i64]) {
    assert!(!values.is_empty(), "dense numeric needs maxDoc values; sparse DV not implemented");
    meta.write_le_i64(-1); // docsWithFieldOffset: all documents have values
    meta.write_le_i64(0); // docsWithFieldLength
    meta.write_le_i16(-1); // jumpTableEntryCount
    meta.write_u8(0xFF); // denseRankPower -1
    meta.write_le_i64(values.len() as i64); // numValues
    write_packed_values(meta, data, values, false);
}

fn write_packed_values(meta: &mut Output, data: &mut Output, values: &[i64], ords: bool) {
    let min = *values.iter().min().expect("non-empty");
    let max = *values.iter().max().expect("non-empty");
    let min = if ords { 0 } else { min };
    if min >= max {
        // all values equal
        meta.write_le_i32(-1); // tablesize
        meta.write_u8(0); // bitsPerValue
        meta.write_le_i64(min);
        meta.write_le_i64(1); // gcd
        meta.write_le_i64(data.len() as i64); // valuesOffset
        meta.write_le_i64(0); // valuesLength
        meta.write_le_i64(-1); // valueJumpTableOffset
        return;
    }
    let bpv = output::unsigned_bits_required((max - min) as u64);
    meta.write_le_i32(-1); // tablesize: no table
    meta.write_u8(bpv as u8);
    meta.write_le_i64(min);
    meta.write_le_i64(1); // gcd: writer freedom, uncompressed
    let start = data.len();
    meta.write_le_i64(start as i64); // valuesOffset
    let packed: Vec<u64> = values.iter().map(|v| (v - min) as u64).collect();
    output::direct_write(data, &packed, bpv);
    meta.write_le_i64((data.len() - start) as i64); // valuesLength
    meta.write_le_i64(-1); // valueJumpTableOffset (no blocks)
}

/// Single-valued SORTED entry body (ordinals + terms dictionary).
/// `ords[doc]` must be a valid index into `terms` (sorted, unique) and cover
/// every doc (dense). For SORTED_SET fields write the multiValued=0 byte first.
pub fn write_sorted_single(
    meta: &mut Output,
    data: &mut Output,
    ords: &[i64],
    terms: &[Vec<u8>],
) {
    assert!(!terms.is_empty() && !ords.is_empty(), "sparse/empty sorted DV not implemented");
    // ords as a dense numeric entry (min pinned to 0, gcd 1)
    meta.write_le_i64(-1);
    meta.write_le_i64(0);
    meta.write_le_i16(-1);
    meta.write_u8(0xFF);
    meta.write_le_i64(ords.len() as i64);
    write_packed_values(meta, data, ords, true);
    write_terms_dict(meta, data, terms);
    write_terms_index(meta, data, terms);
}

/// addTermsDict: 64-term blocks — first term raw (vint len + bytes), the rest
/// prefix-coded (token = min(prefix,15) | min(suffix-1,15)<<4, escape vints)
/// and stored as vint(uncompressedLen) + LZ4 stream (literal-only here).
fn write_terms_dict(meta: &mut Output, data: &mut Output, terms: &[Vec<u8>]) {
    meta.write_vlong(terms.len() as u64);
    meta.write_le_i32(DIRECT_MONOTONIC_BLOCK_SHIFT as i32);

    let num_blocks = (terms.len() as u64 + ((1 << TERMS_DICT_BLOCK_SHIFT) - 1)) >> TERMS_DICT_BLOCK_SHIFT;
    let mut address_values: Vec<i64> = Vec::with_capacity(num_blocks as usize);

    let start = data.len();
    let mut max_length = 0usize;
    let mut max_block_length = 0usize;
    let mut block: Vec<u8> = Vec::new();
    let block_mask = (1u64 << TERMS_DICT_BLOCK_SHIFT) - 1;

    let flush_block = |data: &mut Output, block: &mut Vec<u8>, max_block_length: &mut usize| {
        if !block.is_empty() {
            *max_block_length = (*max_block_length).max(block.len());
            data.write_vint(block.len() as u32);
            output::lz4_store_literals(data, block);
            block.clear();
        }
    };

    for (ord, term) in terms.iter().enumerate() {
        if ord as u64 & block_mask == 0 {
            flush_block(data, &mut block, &mut max_block_length);
            address_values.push((data.len() - start) as i64);
            data.write_vint(term.len() as u32);
            data.write_bytes(term);
        } else {
            let prev = &terms[ord - 1];
            let prefix = prev.iter().zip(term.iter()).take_while(|(a, b)| a == b).count();
            let suffix = term.len() - prefix;
            debug_assert!(suffix > 0, "terms must be unique and sorted");
            block.push((prefix.min(15) | ((suffix - 1).min(15) << 4)) as u8);
            if prefix >= 15 {
                let mut t = Output::new();
                t.write_vint((prefix - 15) as u32);
                block.extend_from_slice(&t.buf);
            }
            if suffix >= 16 {
                let mut t = Output::new();
                t.write_vint((suffix - 16) as u32);
                block.extend_from_slice(&t.buf);
            }
            block.extend_from_slice(&term[prefix..]);
        }
        max_length = max_length.max(term.len());
    }
    flush_block(data, &mut block, &mut max_block_length);

    // block addresses: DirectMonotonic meta into .dvm, data appended to .dvd
    let mut addr_data = Output::new();
    output::direct_monotonic_write(meta, &mut addr_data, 0, &address_values, DIRECT_MONOTONIC_BLOCK_SHIFT);

    meta.write_le_i32(max_length as i32);
    meta.write_le_i32(max_block_length as i32);
    meta.write_le_i64(start as i64); // termsDataOffset
    meta.write_le_i64((data.len() - start) as i64); // termsDataLength
    let addr_start = data.len();
    data.write_bytes(&addr_data.buf);
    meta.write_le_i64(addr_start as i64); // termsAddressesOffset
    meta.write_le_i64((data.len() - addr_start) as i64); // termsAddressesLength
}

/// writeTermsIndex: every 1024th term stores its sort key (shared prefix with
/// the previous block's last term + 1 byte); offsets via DirectMonotonic.
fn write_terms_index(meta: &mut Output, data: &mut Output, terms: &[Vec<u8>]) {
    meta.write_le_i32(REVERSE_INDEX_SHIFT as i32);
    let start = data.len();
    let mask = (1u64 << REVERSE_INDEX_SHIFT) - 1;
    let num_values = 1 + ((terms.len() as u64 + mask) >> REVERSE_INDEX_SHIFT);
    let mut offsets: Vec<i64> = Vec::with_capacity(num_values as usize);
    let mut offset = 0i64;
    let mut previous: &[u8] = &[];
    for (ord, term) in terms.iter().enumerate() {
        let o = ord as u64;
        if o & mask == 0 {
            offsets.push(offset);
            let sort_key_len = if ord == 0 {
                0
            } else {
                // sortKeyLength: shared prefix + 1
                previous.iter().zip(term.iter()).take_while(|(a, b)| a == b).count() + 1
            };
            offset += sort_key_len as i64;
            data.write_bytes(&term[..sort_key_len]);
        } else if o & mask == mask {
            previous = term;
        }
    }
    offsets.push(offset);
    debug_assert_eq!(offsets.len() as u64, num_values);

    let mut addr_data = Output::new();
    output::direct_monotonic_write(meta, &mut addr_data, 0, &offsets, DIRECT_MONOTONIC_BLOCK_SHIFT);

    meta.write_le_i64(start as i64); // termsIndexOffset
    meta.write_le_i64((data.len() - start) as i64); // termsIndexLength
    let addr_start = data.len();
    data.write_bytes(&addr_data.buf);
    meta.write_le_i64(addr_start as i64); // termsIndexAddressesOffset
    meta.write_le_i64((data.len() - addr_start) as i64); // termsIndexAddressesLength
}
