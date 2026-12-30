// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   index/store/Store.java (MetadataSnapshot.loadFromIndexCommit,
//     checksumFromLuceneFile, isReadAsHash, digestToString)
//   index/store/StoreFileMetadata.java (toWriterUuid, isSame,
//     hashEqualsContents)
//   index/store/Store.java (MetadataSnapshot.recoveryDiff)
//
// The metadata of a shard commit's files, as a snapshot records them: each
// file's length, its footer checksum in base 36, the Lucene version that
// wrote it, its content when it is a segments_N or .si file, and the id of
// the writer (the segment's, or the commit's for generation files).

use std::fs;
use std::path::Path;

use core_codec_lucene::codec_util::FOOTER_LENGTH;
use core_codec_lucene::{segment_info, segment_infos, LuceneVersion};

use crate::errors::EsException;
use crate::shard_snapshot::to_base36;

/// StoreFileMetadata
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreFileMetadata {
    pub name: String,
    pub length: i64,
    pub checksum: String,
    pub written_by: String,
    pub hash: Vec<u8>,
    pub writer_uuid: Vec<u8>,
}

/// MetadataSnapshot of one commit
#[derive(Debug, Clone)]
pub struct CommitMetadata {
    pub segments_file: String,
    pub generation: u64,
    /// the segments' files, then segments_N
    pub files: Vec<StoreFileMetadata>,
    pub user_data: std::collections::BTreeMap<String, String>,
    pub num_docs: i64,
}

/// IndexVersions.MINIMUM_COMPATIBLE.luceneVersion()
const MINIMUM_COMPATIBLE_LUCENE: LuceneVersion = LuceneVersion { major: 9, minor: 0, bugfix: 0 };

fn corrupt(msg: impl Into<String>) -> EsException {
    EsException::java("corrupt_index_exception", msg.into())
}

/// IndexFileNames.parseGeneration
fn parse_generation(file: &str) -> i64 {
    let stem = file.split('.').next().unwrap_or(file);
    let parts: Vec<&str> = stem.get(1..).unwrap_or("").split('_').collect();
    if parts.len() == 2 || parts.len() == 4 {
        i64::from_str_radix(parts[1], 36).unwrap_or(0)
    } else {
        0
    }
}

/// Store.MetadataSnapshot.isReadAsHash
pub fn is_read_as_hash(file: &str) -> bool {
    file.rsplit_once('.').is_some_and(|(_, ext)| ext == "si") || file.starts_with("segments_")
}

fn version_key(v: &LuceneVersion) -> (i32, i32, i32) {
    (v.major, v.minor, v.bugfix)
}

/// The CRC32 of a file's bytes up to its footer's checksum, in base 36:
/// what Store.verify compares with the footer's value.
pub fn computed_checksum(bytes: &[u8]) -> String {
    let end = bytes.len().saturating_sub(8);
    to_base36(crc32fast::hash(&bytes[..end]) as i64)
}

/// Store.checksumFromLuceneFile
fn checksum_file(dir: &Path, file: &str, version: &str, read_as_hash: bool, writer_uuid: Vec<u8>) -> Result<StoreFileMetadata, EsException> {
    let bytes = fs::read(dir.join(file)).map_err(|e| EsException::java("no_such_file_exception", format!("{file}: {e}")))?;
    let length = bytes.len();
    if length < FOOTER_LENGTH {
        return Err(corrupt(format!(
            "Cannot retrieve checksum from file: {file} file length must be >= {FOOTER_LENGTH} but was: {length}"
        )));
    }
    // CodecUtil.retrieveChecksum: the footer's checksum
    let footer = i64::from_be_bytes(bytes[length - 8..].try_into().expect("8 bytes"));
    let hash = if read_as_hash {
        let computed = crc32fast::hash(&bytes[..length - 8]) as i64;
        if computed != footer {
            return Err(corrupt(format!("Checksum from footer={footer} did not match computed checksum={computed}")));
        }
        bytes
    } else {
        Vec::new()
    };
    Ok(StoreFileMetadata {
        name: file.to_string(),
        length: length as i64,
        checksum: to_base36(footer),
        written_by: version.to_string(),
        hash,
        writer_uuid,
    })
}

/// MetadataSnapshot.loadFromIndexCommit over the shard's latest commit.
pub fn load_latest_commit(dir: &Path) -> Result<CommitMetadata, EsException> {
    let names: Vec<String> = fs::read_dir(dir)
        .map_err(|e| EsException::java("i_o_exception", e.to_string()))?
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    let (segments_file, _) = segment_infos::latest_segments_file(&names)
        .ok_or_else(|| EsException::new("index_not_found_exception", format!("no segments* file found in {}", dir.display()), 404))?;
    load_commit(dir, &segments_file)
}

/// SegmentInfos.totalMaxDoc of the shard's latest commit: what
/// ReadOnlyEngine.getSafeCommitInfo counts for a closed copy.
pub fn latest_commit_total_max_doc(dir: &Path) -> Result<i64, EsException> {
    let names: Vec<String> = fs::read_dir(dir)
        .map_err(|e| EsException::java("i_o_exception", e.to_string()))?
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    let (segments_file, generation) = segment_infos::latest_segments_file(&names)
        .ok_or_else(|| EsException::new("index_not_found_exception", format!("no segments* file found in {}", dir.display()), 404))?;
    let raw = fs::read(dir.join(&segments_file)).map_err(|e| EsException::java("i_o_exception", e.to_string()))?;
    let infos = segment_infos::read_commit(&raw, generation).map_err(|e| corrupt(e.to_string()))?;
    let mut total = 0i64;
    for sci in &infos.segments {
        let si_name = format!("{}.si", sci.name);
        let si_bytes = fs::read(dir.join(&si_name)).map_err(|e| EsException::java("no_such_file_exception", format!("{si_name}: {e}")))?;
        total += segment_info::read(&si_bytes, &sci.id, &sci.name).map_err(|e| corrupt(e.to_string()))?.max_doc as i64;
    }
    Ok(total)
}

/// MetadataSnapshot.loadFromIndexCommit over the commit of `segments_file`.
pub fn load_commit(dir: &Path, segments_file: &str) -> Result<CommitMetadata, EsException> {
    let segments_file = segments_file.to_string();
    let generation = segments_file
        .strip_prefix("segments_")
        .and_then(|g| u64::from_str_radix(g, 36).ok())
        .ok_or_else(|| corrupt(format!("[{segments_file}] is not a segments file")))?;
    let raw = fs::read(dir.join(&segments_file)).map_err(|e| EsException::java("i_o_exception", e.to_string()))?;
    let infos = segment_infos::read_commit(&raw, generation).map_err(|e| corrupt(e.to_string()))?;
    let mut files = Vec::new();
    let mut num_docs = 0i64;
    let mut max_version = infos.min_segment_lucene_version;
    for sci in &infos.segments {
        let si_name = format!("{}.si", sci.name);
        let si_bytes = fs::read(dir.join(&si_name)).map_err(|e| EsException::java("no_such_file_exception", format!("{si_name}: {e}")))?;
        let si = segment_info::read(&si_bytes, &sci.id, &sci.name).map_err(|e| corrupt(e.to_string()))?;
        // Lucene.getNumDocs
        num_docs += (si.max_doc - sci.del_count - sci.soft_del_count) as i64;
        let version = si.version;
        if max_version.is_none_or(|m| version_key(&version) >= version_key(&m)) {
            max_version = Some(version);
        }
        // StoreFileMetadata.toWriterUuid: the ids, as their bytes
        let segment_info_id = sci.id.to_vec();
        let commit_info_id = sci.sci_id.map(|id| id.to_vec()).unwrap_or_default();
        // SegmentCommitInfo.files(): the segment's, the live docs, the
        // field infos updates, the doc values updates
        let mut seg_files = si.files.clone();
        if sci.del_gen != -1 {
            seg_files.push(format!("{}_{}.liv", sci.name, to_base36(sci.del_gen)));
        }
        seg_files.extend(sci.field_infos_files.iter().cloned());
        for fs in sci.dv_update_files.values() {
            seg_files.extend(fs.iter().cloned());
        }
        for f in seg_files {
            let writer = if parse_generation(&f) == 0 { segment_info_id.clone() } else { commit_info_id.clone() };
            files.push(checksum_file(dir, &f, &version.to_string(), is_read_as_hash(&f), writer)?);
        }
    }
    let max_version = max_version.unwrap_or(MINIMUM_COMPATIBLE_LUCENE);
    files.push(checksum_file(dir, &segments_file, &max_version.to_string(), true, infos.id.to_vec())?);
    Ok(CommitMetadata { segments_file, generation, files, user_data: infos.user_data.clone(), num_docs })
}

impl StoreFileMetadata {
    /// hashEqualsContents: the hash is the file itself (a segments_N or
    /// .si file), its footer checksum the file's
    pub fn hash_equals_contents(&self) -> bool {
        let n = self.hash.len();
        if n as i64 != self.length || n < FOOTER_LENGTH {
            return false;
        }
        let checksum = i64::from_be_bytes(self.hash[n - 8..].try_into().expect("8 bytes"));
        to_base36(checksum) == self.checksum
    }

    /// isSame: the same contents when both have them, else the same
    /// writer (when both name one), length, checksum and hash
    pub fn is_same(&self, other: &StoreFileMetadata) -> bool {
        if self.hash_equals_contents() {
            return self.hash == other.hash;
        }
        if !self.writer_uuid.is_empty() && !other.writer_uuid.is_empty() && self.writer_uuid != other.writer_uuid {
            return false;
        }
        self.length == other.length && self.checksum == other.checksum && self.hash == other.hash
    }
}

/// The files of a snapshot in the order Elasticsearch iterates them: its
/// file map is a java.util.HashMap keyed by name (the order is on the
/// wire, in a recovery's file lists)
pub fn hash_map_ordered(files: &[StoreFileMetadata]) -> Vec<StoreFileMetadata> {
    let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
    core_codec_lucene::java_hash::hash_map_order(&names).into_iter().map(|i| files[i].clone()).collect()
}

/// Store.RecoveryDiff: the source's files the target has the same, has
/// different, and lacks
#[derive(Debug, Default, Clone, PartialEq)]
pub struct RecoveryDiff {
    pub identical: Vec<StoreFileMetadata>,
    pub different: Vec<StoreFileMetadata>,
    pub missing: Vec<StoreFileMetadata>,
}

/// MetadataSnapshot.recoveryDiff of the source's files (in their
/// iteration order, hash_map_ordered) against the target's. A segment's
/// files count as identical only all together, its generation files
/// (live docs, doc values and field infos updates) only with the rest;
/// the commit's segments_N is identical only when every segment is.
pub fn recovery_diff(source: &[StoreFileMetadata], target: &[StoreFileMetadata]) -> RecoveryDiff {
    let target_of = |name: &str| target.iter().find(|t| t.name == name);
    // by segment, in the order of a HashMap filled by computeIfAbsent
    let mut segment_names: Vec<String> = Vec::new();
    let mut groups: Vec<(Vec<&StoreFileMetadata>, Vec<&StoreFileMetadata>)> = Vec::new();
    let mut per_commit: Vec<&StoreFileMetadata> = Vec::new();
    for f in source {
        if f.name.starts_with('_') {
            // IndexFileNames.parseSegmentName
            let segment = segment_name(&f.name).to_string();
            let i = match segment_names.iter().position(|s| *s == segment) {
                Some(i) => i,
                None => {
                    segment_names.push(segment);
                    groups.push((Vec::new(), Vec::new()));
                    groups.len() - 1
                }
            };
            if parse_generation(&f.name) > 0 {
                groups[i].1.push(f);
            } else {
                groups[i].0.push(f);
            }
        } else {
            per_commit.push(f);
        }
    }
    let mut diff = RecoveryDiff::default();
    // groupComparer: identical only as a whole
    let compare = |group: &[&StoreFileMetadata], diff: &mut RecoveryDiff| -> bool {
        let mut identical = true;
        let mut tmp = Vec::new();
        for f in group {
            match target_of(&f.name) {
                None => {
                    identical = false;
                    diff.missing.push((*f).clone());
                }
                Some(t) if identical && t.is_same(f) => tmp.push((*f).clone()),
                Some(_) => {
                    identical = false;
                    diff.different.push((*f).clone());
                }
            }
        }
        if identical {
            diff.identical.extend(tmp);
        } else {
            diff.different.extend(tmp);
        }
        identical
    };
    let all_different = |group: &[&StoreFileMetadata], diff: &mut RecoveryDiff| {
        for f in group {
            match target_of(&f.name) {
                None => diff.missing.push((*f).clone()),
                Some(_) => diff.different.push((*f).clone()),
            }
        }
    };
    let names: Vec<&str> = segment_names.iter().map(String::as_str).collect();
    let mut segments_identical = true;
    for i in core_codec_lucene::java_hash::compute_if_absent_order(&names) {
        let (plain, generational) = &groups[i];
        if compare(plain, &mut diff) {
            segments_identical = compare(generational, &mut diff) && segments_identical;
        } else {
            segments_identical = false;
            all_different(generational, &mut diff);
        }
    }
    if segments_identical {
        compare(&per_commit, &mut diff);
    } else {
        all_different(&per_commit, &mut diff);
    }
    diff
}

/// IndexFileNames.parseSegmentName: the name up to its first '_' after
/// the leading character, else up to its first '.'
fn segment_name(file: &str) -> &str {
    let end = file.get(1..).and_then(|rest| rest.find('_')).map(|i| i + 1).or_else(|| file.find('.'));
    end.map_or(file, |e| &file[..e])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_read_as_hash_and_generations() {
        assert!(is_read_as_hash("_0.si") && is_read_as_hash("segments_3"));
        assert!(!is_read_as_hash("_0.cfs") && !is_read_as_hash("_0_1.liv"));
        assert_eq!((parse_generation("_0_1.liv"), parse_generation("_0.cfs"), parse_generation("_a_z.fnm")), (1, 0, 35));
    }

    fn file(name: &str, checksum: &str, writer: u8) -> StoreFileMetadata {
        StoreFileMetadata {
            name: name.into(),
            length: 100,
            checksum: checksum.into(),
            written_by: "10.5.2".into(),
            hash: Vec::new(),
            writer_uuid: vec![writer],
        }
    }

    #[test]
    fn a_recovery_diff_compares_segments_as_a_whole() {
        assert_eq!((segment_name("_0_1.liv"), segment_name("_a.si"), segment_name("_0_Lucene90_0.dvd")), ("_0", "_a", "_0"));
        let source = vec![file("_0.cfs", "a", 1), file("_0.si", "b", 1), file("_1.cfs", "c", 2), file("segments_3", "d", 3)];
        // the target has segment _0 the same, _1 written by another writer
        let target = vec![file("_0.cfs", "a", 1), file("_0.si", "b", 1), file("_1.cfs", "c", 9)];
        let diff = recovery_diff(&source, &target);
        let names = |v: &[StoreFileMetadata]| v.iter().map(|f| f.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&diff.identical), ["_0.cfs", "_0.si"]);
        assert_eq!(names(&diff.different), ["_1.cfs"]);
        // a segment differs: the commit point is recovered too
        assert_eq!(names(&diff.missing), ["segments_3"]);
        // nothing on the target: everything is missing
        let diff = recovery_diff(&source, &[]);
        assert_eq!((diff.identical.len(), diff.different.len(), diff.missing.len()), (0, 0, 4));
    }
}
