// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   libs/columnar/src/main/java/org/elasticsearch/columnar/ColumNARDocValuesConsumer.java
//   libs/columnar/src/main/java/org/elasticsearch/columnar/ColumNARDocValuesFormat.java
//   libs/columnar/src/main/java/org/elasticsearch/columnar/ColumnarFormat.java
//   libs/columnar/src/main/java/org/elasticsearch/columnar/ColumnarFieldType.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The ColumNAR doc-values format ("ColumNAR"), the flush side: a binary
// doc-values field becomes a column, its metadata kept in .cnm and its
// bytes spread over five files every column of the segment shares (.cnd
// data, .cna addressing, .cnl lengths, .cnn navigation, .cns skip index).
// Each file starts with an index header naming its codec, and the meta
// file lists the columns in the order they were written, ending at -1.
//
// The server routes only string columns here (ColumnarDocValuesFormatSelector
// answers STRING for every field), so this writer takes string columns; a
// numeric column is the library's alone and has no caller in the server.

use core_codec_lucene::output::Output;

use crate::columnar_string::{write_string_column, StringColumnOptions, StringDoc};
use crate::columnar_substrate::{write_header, ColumnOutputs};

/// ColumnarFormat.NAME, the per-field doc-values format name
pub const FORMAT_NAME: &str = "ColumNAR";

pub const DATA_CODEC: &str = "ColumNARData";
pub const DATA_EXTENSION: &str = "cnd";
pub const META_CODEC: &str = "ColumNARMeta";
pub const META_EXTENSION: &str = "cnm";
pub const SKIP_CODEC: &str = "ColumNARSkipIndex";
pub const SKIP_EXTENSION: &str = "cns";
pub const ADDRESSING_CODEC: &str = "ColumNARAddressing";
pub const ADDRESSING_EXTENSION: &str = "cna";
pub const LENGTHS_CODEC: &str = "ColumNARLengths";
pub const LENGTHS_EXTENSION: &str = "cnl";
pub const NAVIGATION_CODEC: &str = "ColumNARNavigation";
pub const NAVIGATION_EXTENSION: &str = "cnn";

/// The framing of a string column's values in its binary doc values.
pub const COLUMNAR_PAYLOAD: u8 = 0;
pub const PLAIN: u8 = 1;

/// ColumnarFieldType ids
pub const TYPE_LONG: u8 = 0;
pub const TYPE_DOUBLE: u8 = 1;
pub const TYPE_STRING: u8 = 2;

/// One string field of a flush: its field number, how its values are
/// written, and its documents in doc order.
pub struct StringField<'a> {
    pub number: i32,
    pub options: StringColumnOptions,
    pub docs: &'a [StringDoc],
}

/// ColumNARDocValuesConsumer over one segment: the six files, named by
/// extension, in the order Java closes them.
pub fn write_files(segment_id: &[u8; 16], suffix: &str, max_doc: u32, fields: &[StringField<'_>]) -> Vec<(&'static str, Vec<u8>)> {
    let mut outputs = ColumnOutputs::default();
    let mut skip_index = Output::new();
    let mut meta = Output::new();
    write_header(&mut outputs.data, DATA_CODEC, segment_id, suffix);
    write_header(&mut outputs.addressing, ADDRESSING_CODEC, segment_id, suffix);
    write_header(&mut outputs.lengths, LENGTHS_CODEC, segment_id, suffix);
    write_header(&mut outputs.navigation, NAVIGATION_CODEC, segment_id, suffix);
    write_header(&mut skip_index, SKIP_CODEC, segment_id, suffix);
    write_header(&mut meta, META_CODEC, segment_id, suffix);
    let mut entries = Vec::with_capacity(fields.len());
    for field in fields {
        let metadata = write_string_column(max_doc, field.docs, &field.options, &mut outputs, &mut skip_index);
        entries.push((field.number, field.options.single_valued, metadata));
    }
    for (number, single_valued, metadata) in &entries {
        meta.write_le_i32(*number);
        meta.write_u8(TYPE_STRING);
        meta.write_u8(if *single_valued { PLAIN } else { COLUMNAR_PAYLOAD });
        metadata.write_to(&mut meta);
    }
    meta.write_le_i32(-1);
    meta.write_footer();
    let ColumnOutputs { mut data, mut addressing, mut lengths, mut navigation } = outputs;
    data.write_footer();
    addressing.write_footer();
    lengths.write_footer();
    navigation.write_footer();
    skip_index.write_footer();
    vec![
        (DATA_EXTENSION, data.buf),
        (ADDRESSING_EXTENSION, addressing.buf),
        (LENGTHS_EXTENSION, lengths.buf),
        (NAVIGATION_EXTENSION, navigation.buf),
        (SKIP_EXTENSION, skip_index.buf),
        (META_EXTENSION, meta.buf),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_carry_headers_and_footers() {
        let docs: Vec<StringDoc> =
            (0..10).map(|i| StringDoc { doc: i, slots: vec![Some(if i % 2 == 0 { b"a".to_vec() } else { b"b".to_vec() })] }).collect();
        let fields = [StringField { number: 3, options: StringColumnOptions::DEFAULT, docs: &docs }];
        let files = write_files(&[7u8; 16], "0", 10, &fields);
        assert_eq!(files.len(), 6);
        for (_, bytes) in &files {
            assert_eq!(&bytes[..4], &[0x3f, 0xd7, 0x6c, 0x17], "a codec header");
            assert_eq!(&bytes[bytes.len() - 16..bytes.len() - 12], &[0xc0, 0x28, 0x93, 0xe8], "a codec footer");
        }
    }

    fn read_vint(b: &[u8], p: &mut usize) -> u32 {
        let (mut v, mut shift) = (0u32, 0);
        loop {
            let x = b[*p];
            *p += 1;
            v |= ((x & 0x7f) as u32) << shift;
            if x < 0x80 {
                return v;
            }
            shift += 7;
        }
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex")).collect()
    }

    /// Byte comparison against a reference node's columns, captured by
    /// test-oracles/columnar_string_probe.py into $CZ_COLUMNAR_CASES.
    #[test]
    #[ignore]
    fn columnar_oracle() {
        let root = std::env::var("CZ_COLUMNAR_CASES").expect("CZ_COLUMNAR_CASES names the captured cases");
        let mut cases: Vec<_> = std::fs::read_dir(&root).expect("cases").map(|e| e.expect("entry").path()).collect();
        cases.sort();
        let mut failed = Vec::new();
        for case in cases {
            let name = case.file_name().unwrap().to_string_lossy().into_owned();
            let meta = std::fs::read(case.join("es.cnm")).expect("es.cnm");
            // the index header: magic, codec, version, segment id, suffix
            let mut p = 4;
            let codec_len = read_vint(&meta, &mut p) as usize;
            p += codec_len + 4;
            let segment_id: [u8; 16] = meta[p..p + 16].try_into().unwrap();
            p += 16;
            let suffix_len = meta[p] as usize;
            let suffix = std::str::from_utf8(&meta[p + 1..p + 1 + suffix_len]).unwrap().to_string();
            p += 1 + suffix_len;
            let number = i32::from_le_bytes(meta[p..p + 4].try_into().unwrap());
            assert_eq!(meta[p + 4], TYPE_STRING, "{name}: a string column");
            let single_valued = meta[p + 5] == PLAIN;
            let text = std::fs::read_to_string(case.join("docs.txt")).expect("docs.txt");
            let mut lines = text.lines();
            let max_doc: u32 = lines.next().unwrap().split('\t').nth(1).unwrap().parse().unwrap();
            let docs: Vec<StringDoc> = lines
                .map(|line| {
                    let mut cells = line.split('\t');
                    let doc = cells.next().unwrap().parse().unwrap();
                    let slots = cells.map(|c| if c == "~" { None } else { Some(hex(c)) }).collect();
                    StringDoc { doc, slots }
                })
                .collect();
            let options = StringColumnOptions::DEFAULT.with_single_valued(single_valued);
            let fields = [StringField { number, options, docs: &docs }];
            for (ext, ours) in write_files(&segment_id, &suffix, max_doc, &fields) {
                let theirs = std::fs::read(case.join(format!("es.{ext}"))).expect("a reference file");
                if ours == theirs {
                    continue;
                }
                let at = ours.iter().zip(&theirs).position(|(a, b)| a != b).unwrap_or(ours.len().min(theirs.len()));
                failed.push(format!("{name}.{ext}: {} bytes against {}, first difference at {at}", ours.len(), theirs.len()));
            }
            eprintln!("{name}: compared");
        }
        assert!(failed.is_empty(), "differences:\n{}", failed.join("\n"));
    }
}
