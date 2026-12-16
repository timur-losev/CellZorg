// SPDX-License-Identifier: AGPL-3.0-only
// Method: original.
//
// Print a MetadataStateFormat file (state-N.st, retention-leases-N.st,
// node-N.st, manifest-N.st) as JSON.
fn main() {
    let path = std::env::args().nth(1).expect("usage: state_file_dump <file.st>");
    let bytes = std::fs::read(&path).expect("read");
    match es_codec::state_format::decode(&bytes) {
        Ok(v) => println!("{}", serde_json::to_string_pretty(&v).expect("json")),
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1)
        }
    }
}
