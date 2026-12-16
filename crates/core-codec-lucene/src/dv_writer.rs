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
    write_packed_values_pub(meta, data, values, false);
}

pub fn write_packed_values_pub(meta: &mut Output, data: &mut Output, values: &[i64], ords: bool) {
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
    write_packed_values_pub(meta, data, ords, true);
    write_terms_dict_pub(meta, data, terms);
    write_terms_index_pub(meta, data, terms);
}

/// addTermsDict: 64-term blocks — first term raw (vint len + bytes), the rest
/// prefix-coded (token = min(prefix,15) | min(suffix-1,15)<<4, escape vints)
/// and stored as vint(uncompressedLen) + LZ4 stream (literal-only here).
pub fn write_terms_dict_pub(meta: &mut Output, data: &mut Output, terms: &[Vec<u8>]) {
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
pub fn write_terms_index_pub(meta: &mut Output, data: &mut Output, terms: &[Vec<u8>]) {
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

// ---------------- IndexedDISI writing ----------------

/// IndexedDISI.writeBitSet: per populated 65536-doc block — SPARSE (u16 low
/// bits, cardinality <= 4095), DENSE (rank table + 1024 LE longs) or ALL;
/// then the 0x7FFF terminator block and the block jump table.
/// Returns jumpTableEntryCount.
pub fn write_disi(out: &mut Output, docs: &[i32], dense_rank_power: i8) -> i16 {
    assert!(!docs.is_empty(), "DISI needs at least one doc");
    let origo = out.len();
    let mut jumps: Vec<(i32, i32)> = Vec::new();
    let mut last_block = 0i32;
    let mut total_cardinality = 0i32;

    let mut add_jumps = |jumps: &mut Vec<(i32, i32)>, offset: i64, index: i32, start: i32, end: i32| {
        for _ in start..end {
            jumps.push((index, offset as i32));
        }
    };

    let mut i = 0usize;
    while i < docs.len() {
        let block = docs[i] >> 16;
        let mut j = i;
        while j < docs.len() && docs[j] >> 16 == block {
            j += 1;
        }
        let block_docs = &docs[i..j];
        let cardinality = block_docs.len() as i32;
        add_jumps(&mut jumps, (out.len() - origo) as i64, total_cardinality, last_block, block + 1);
        last_block = block + 1;
        flush_disi_block(out, block, block_docs, dense_rank_power);
        total_cardinality += cardinality;
        i = j;
    }
    add_jumps(&mut jumps, (out.len() - origo) as i64, total_cardinality, last_block, last_block + 1);
    // terminator: block 0x7FFF with the single bit 0xFFFF
    flush_disi_block(out, 0x7FFF, &[0x7FFF_FFFF], dense_rank_power);

    let mut block_count = last_block + 1;
    if block_count == 2 {
        block_count = 0;
    }
    for (index, offset) in jumps.iter().take(block_count as usize) {
        out.write_le_i32(*index);
        out.write_le_i32(*offset);
    }
    block_count as i16
}

fn flush_disi_block(out: &mut Output, block: i32, block_docs: &[i32], dense_rank_power: i8) {
    let cardinality = block_docs.len() as i32;
    out.write_le_i16(block as i16);
    out.write_le_i16((cardinality - 1) as i16);
    if cardinality > 4095 {
        if cardinality != 65536 {
            // DENSE: bitmap of 1024 longs (+ optional rank)
            let mut bits = [0u64; 1024];
            for d in block_docs {
                let low = (*d & 0xFFFF) as usize;
                bits[low >> 6] |= 1u64 << (low & 63);
            }
            if dense_rank_power != -1 {
                let longs_per_rank = 1usize << (dense_rank_power - 6);
                let rank_index_shift = dense_rank_power - 7;
                let mut rank = vec![0u8; 1024 >> rank_index_shift];
                let mut bit_count = 0u32;
                for (word, w) in bits.iter().enumerate() {
                    if word & (longs_per_rank - 1) == 0 {
                        let idx = word >> rank_index_shift;
                        rank[idx] = (bit_count >> 8) as u8;
                        rank[idx + 1] = (bit_count & 0xFF) as u8;
                    }
                    bit_count += w.count_ones();
                }
                out.write_bytes(&rank);
            }
            for w in bits {
                out.write_le_i64(w as i64);
            }
        }
        // ALL: nothing
    } else {
        for d in block_docs {
            out.write_le_i16((*d & 0xFFFF) as i16);
        }
    }
}

/// Sparse NUMERIC field: values aligned with `docs` (ascending docIDs).
pub fn write_numeric_sparse(
    meta: &mut Output,
    data: &mut Output,
    docs: &[i32],
    values: &[i64],
) {
    assert_eq!(docs.len(), values.len());
    assert!(!docs.is_empty(), "empty dv fields not supported yet");
    let offset = data.len();
    meta.write_le_i64(offset as i64); // docsWithFieldOffset
    let jump_entries = write_disi(data, docs, 9);
    meta.write_le_i64((data.len() - offset) as i64); // docsWithFieldLength
    meta.write_le_i16(jump_entries);
    meta.write_u8(9); // denseRankPower
    meta.write_le_i64(values.len() as i64); // numValues
    write_packed_values_pub(meta, data, values, false);
}

/// Sparse single-valued SORTED (as SORTED_SET multiValued=0 body).
pub fn write_sorted_single_sparse(
    meta: &mut Output,
    data: &mut Output,
    docs: &[i32],
    ords: &[i64],
    terms: &[Vec<u8>],
) {
    assert_eq!(docs.len(), ords.len());
    assert!(!terms.is_empty() && !ords.is_empty(), "empty dv fields not supported yet");
    let offset = data.len();
    meta.write_le_i64(offset as i64);
    let jump_entries = write_disi(data, docs, 9);
    meta.write_le_i64((data.len() - offset) as i64);
    meta.write_le_i16(jump_entries);
    meta.write_u8(9);
    meta.write_le_i64(ords.len() as i64);
    write_packed_values_pub(meta, data, ords, true);
    write_terms_dict_pub(meta, data, terms);
    write_terms_index_pub(meta, data, terms);
}
