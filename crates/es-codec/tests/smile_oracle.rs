// SPDX-License-Identifier: AGPL-3.0-only
// Method: original.
//
// Byte-for-byte check of the Smile generator against reference output of
// Elasticsearch 9.6.0's own Smile XContentBuilder (tests/smile/*.smile,
// produced by test-oracles/FormatOracle.java from tests/smile/*.json).

use std::path::Path;

use es_codec::smile_gen::SmileGenerator;

#[test]
fn generator_matches_elasticsearch_bytes() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/smile");
    let mut cases = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let expected = std::fs::read(path.with_extension("smile")).unwrap();
        let mut g = SmileGenerator::new();
        g.json(&json);
        let got = g.finish();
        if got != expected {
            let at = got.iter().zip(&expected).position(|(a, b)| a != b).unwrap_or(got.len().min(expected.len()));
            panic!(
                "{}: first difference at byte {at} (got {} bytes, expected {}); got {:02x?} expected {:02x?}",
                path.display(),
                got.len(),
                expected.len(),
                &got[at.saturating_sub(8)..(at + 16).min(got.len())],
                &expected[at.saturating_sub(8)..(at + 16).min(expected.len())]
            );
        }
        let decoded = es_codec::smile::decode(&expected).unwrap();
        assert_eq!(decoded, json, "{}: decoder disagrees", path.display());
        cases += 1;
    }
    assert!(cases >= 5);
}
