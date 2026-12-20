// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   index/engine/Engine.java (getSegmentInfo, fillSegmentInfo), index/engine/Segment.java (the
//     generation), index/engine/NoOpEngine.java (a reader without leaves), index/shard/IndexShard.java
//     (segments)
//   (from the repository root, Apache-2.0 Lucene 10.5.2) lucene/core/src/java/org/apache/lucene/index/
//     SegmentCommitInfo.java (sizeInBytes)
//
// The segments of one shard copy as the indices segments API reports
// them: those its readers search, those only its internal reader holds,
// and those its last commit lists, each marked searchable and committed.

use std::path::Path;

use core_codec_lucene::index_writer::SegmentFigures;
use core_codec_lucene::LuceneVersion;

use crate::errors::EsException;
use crate::engine::INDEX_DIR;
use crate::shard::{ClosedShard, IndexShard};
use crate::shard_stats::read_latest_commit_segments;

/// Engine's Segment: one segment of a shard copy.
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub name: String,
    /// the name's number, in base 36
    pub generation: i64,
    pub committed: bool,
    pub search: bool,
    pub num_docs: i32,
    pub deleted_docs: i32,
    pub size_in_bytes: i64,
    pub version: LuceneVersion,
    pub compound: bool,
}

/// SegmentCommitInfo.sizeInBytes: the lengths of its files (a file gone
/// counts nothing).
fn size_in_bytes(dir: &Path, s: &SegmentFigures) -> i64 {
    s.files_in_iteration_order().iter().filter_map(|f| std::fs::metadata(dir.join(f)).ok()).map(|m| m.len() as i64).sum()
}

fn segment(dir: &Path, s: &SegmentFigures, search: bool, committed: bool) -> Segment {
    Segment {
        name: s.name.clone(),
        generation: i64::from_str_radix(&s.name[1..], 36).unwrap_or(-1),
        committed,
        search,
        num_docs: s.max_doc - s.deleted,
        deleted_docs: s.deleted,
        size_in_bytes: size_in_bytes(dir, s),
        version: s.version,
        compound: s.compound,
    }
}

/// Engine.getSegmentInfo: the external reader's segments (searchable),
/// the internal reader's others, then the last commit's: a segment a
/// reader holds is marked committed, one only the commit lists is added
/// (its documents counted from the commit's deletes). Sorted by
/// generation.
fn segment_info(dir: &Path, external: &[SegmentFigures], internal: &[SegmentFigures], committed: &[SegmentFigures]) -> Vec<Segment> {
    let mut segments: Vec<Segment> = external.iter().map(|s| segment(dir, s, true, false)).collect();
    for s in internal {
        if !segments.iter().any(|x| x.name == s.name) {
            segments.push(segment(dir, s, false, false));
        }
    }
    for s in committed {
        match segments.iter_mut().find(|x| x.name == s.name) {
            Some(x) => x.committed = true,
            None => segments.push(segment(dir, s, false, true)),
        }
    }
    // Arrays.sort: stable, by generation
    segments.sort_by_key(|s| s.generation);
    segments
}

/// IndexShard.segments of a started copy.
pub fn shard_segments(shard: &IndexShard) -> Result<Vec<Segment>, EsException> {
    let engine = &shard.engine;
    let dir = engine.index_dir();
    let committed = read_latest_commit_segments(dir).map_err(|e| EsException::internal(e.to_string()))?;
    let (internal, external) = engine.reader_views();
    Ok(segment_info(dir, &external.segment_figures, &internal.segment_figures, &committed))
}

/// The segments of a copy of a closed index: its NoOpEngine reader has no
/// leaves, so the last commit's segments, none searchable.
pub fn closed_shard_segments(shard: &ClosedShard) -> Result<Vec<Segment>, EsException> {
    let dir = shard.path().join(INDEX_DIR);
    let committed = read_latest_commit_segments(&dir).map_err(|e| EsException::internal(e.to_string()))?;
    Ok(segment_info(&dir, &[], &[], &committed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fig(name: &str, max_doc: i32, deleted: i32) -> SegmentFigures {
        SegmentFigures {
            name: name.into(),
            max_doc,
            deleted,
            info_files: Vec::new(),
            generation_files: Vec::new(),
            version: LuceneVersion { major: 10, minor: 5, bugfix: 2 },
            compound: true,
        }
    }

    #[test]
    fn readers_then_commit_by_generation() {
        let dir = Path::new("does-not-exist");
        let external = [fig("_a", 3, 0)];
        let internal = [fig("_a", 3, 0), fig("_b", 2, 1)];
        let committed = [fig("_2", 5, 2), fig("_a", 3, 1)];
        let got = segment_info(dir, &external, &internal, &committed);
        let summary: Vec<(&str, i64, bool, bool, i32, i32)> =
            got.iter().map(|s| (s.name.as_str(), s.generation, s.search, s.committed, s.num_docs, s.deleted_docs)).collect();
        assert_eq!(
            summary,
            vec![("_2", 2, false, true, 3, 2), ("_a", 10, true, true, 3, 0), ("_b", 11, false, false, 1, 1)]
        );
    }
}
