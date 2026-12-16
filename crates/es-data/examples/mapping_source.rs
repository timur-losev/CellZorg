// SPDX-License-Identifier: AGPL-3.0-only
// Method: original.
//
// Reads a JSON array of mappings (as given to create-index) on stdin and
// prints one line per mapping: the stored mapping source, or the error.

use std::io::Read;

fn main() {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).expect("read stdin");
    let cases: Vec<serde_json::Value> = serde_json::from_str(&input).expect("a JSON array of mappings");
    for m in &cases {
        match es_data::mapping::Mapping::parse(m) {
            Ok(parsed) => {
                println!("{}", String::from_utf8(es_data::mapping_source::mapping_source_bytes(&parsed)).unwrap())
            }
            Err(e) => println!("ERROR {}: {}", e.error_type, e.reason),
        }
    }
}
