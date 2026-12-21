// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/rest/action/admin/cluster/RestGetSnapshotsAction.java
//   server/src/main/java/org/elasticsearch/action/admin/cluster/snapshots/get/GetSnapshotsRequest.java (validate)
//   server/src/main/java/org/elasticsearch/action/admin/cluster/snapshots/get/TransportGetSnapshotsAction.java
//   server/src/main/java/org/elasticsearch/action/admin/cluster/snapshots/get/SnapshotNamePredicate.java
//   server/src/main/java/org/elasticsearch/action/admin/cluster/snapshots/get/FromSortValuePredicates.java
//   server/src/main/java/org/elasticsearch/action/admin/cluster/snapshots/get/AfterPredicates.java
//   server/src/main/java/org/elasticsearch/action/admin/cluster/snapshots/get/After.java
//   server/src/main/java/org/elasticsearch/action/admin/cluster/snapshots/get/SnapshotSortKey.java
//   server/src/main/java/org/elasticsearch/action/admin/cluster/snapshots/get/SnapshotInfoCollector.java
//   server/src/main/java/org/elasticsearch/action/admin/cluster/snapshots/get/GetSnapshotsResponse.java
//   server/src/main/java/org/elasticsearch/snapshots/SnapshotInfo.java (toXContentExternal)
//   server/src/main/java/org/elasticsearch/snapshots/SnapshotShardFailure.java (toXContent)
//
// Listing the snapshots of the registered repositories. No snapshot is
// ever in progress on this node, so `_current` matches nothing and every
// snapshot comes from a repository's data and its snap-*.dat blob.
//
// JVM artifact: Elasticsearch loads the SnapshotInfo blobs on the
// SNAPSHOT_META pool, throttled, and gathers them through ref-counting
// listeners; here they are read in order, one after the other. The
// bounded collector's priority queue (which keeps only offset + size of
// them in memory) becomes a sort of all the matches; the page is the
// same.

use std::cmp::Ordering;

use es_index::errors::{repository, repository_missing, EsException};
use es_index::repositories_metadata::RepositoryMetadata;
use es_index::repository_data::{RepositoryData, SnapshotId};
use es_index::snapshot_info::{SnapshotInfo, SnapshotState};
use es_index::stats::XContentBuilder;
use serde_json::Value;

use crate::action::Node;
use crate::glob::{glob_match, is_simple_match_pattern};
use crate::http::Response;
use crate::indices_options::split_string_by_comma;
use crate::repositories::{create_repository, get_repository_data, is_match_all, resolve_repositories};
use crate::rest::{java_parse_long, number_format, value_as_bool, RestRequest};

/// GetSnapshotsRequest.CURRENT_SNAPSHOT
const CURRENT_SNAPSHOT: &str = "_current";
/// GetSnapshotsRequest.NO_POLICY_PATTERN
const NO_POLICY_PATTERN: &str = "_none";
/// GetSnapshotsRequest.NO_LIMIT
const NO_LIMIT: i32 = -1;
/// SnapshotsService.POLICY_ID_METADATA_FIELD
const POLICY_ID_METADATA_FIELD: &str = "policy";

const ALL_STATES: [SnapshotState; 5] =
    [SnapshotState::InProgress, SnapshotState::Success, SnapshotState::Failed, SnapshotState::Partial, SnapshotState::Incompatible];

/// SnapshotSortKey
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SortKey {
    StartTime,
    Name,
    Duration,
    Indices,
    Shards,
    FailedShards,
    Repository,
}

impl SortKey {
    /// SnapshotSortKey.of
    fn of(name: &str) -> Result<SortKey, EsException> {
        Ok(match name {
            "start_time" => SortKey::StartTime,
            "name" => SortKey::Name,
            "duration" => SortKey::Duration,
            "index_count" => SortKey::Indices,
            "shard_count" => SortKey::Shards,
            "failed_shard_count" => SortKey::FailedShards,
            "repository" => SortKey::Repository,
            _ => return Err(EsException::illegal_argument(format!("unknown sort key [{name}]"))),
        })
    }
}

/// After: the ?after cursor
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct After {
    value: String,
    repo_name: String,
    snapshot_name: String,
}

impl After {
    /// After.decodeAfterQueryParam (Base64.getUrlDecoder)
    fn decode(param: &str) -> Result<After, EsException> {
        let bytes = base64_url_decode(param)?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        // String.split(","): trailing empty strings are removed
        let mut parts: Vec<&str> = text.split(',').collect();
        while parts.len() > 1 && parts.last() == Some(&"") {
            parts.pop();
        }
        if parts.len() != 3 || text.is_empty() {
            return Err(EsException::illegal_argument(format!("invalid ?after parameter [{param}]")));
        }
        Ok(After { value: parts[0].to_string(), repo_name: parts[1].to_string(), snapshot_name: parts[2].to_string() })
    }

    /// After.fromSnapshotInfo
    fn from_listed(l: &Listed, sort: SortKey) -> After {
        let value = match sort {
            SortKey::StartTime => l.info.start_time.to_string(),
            SortKey::Name => l.info.name.clone(),
            SortKey::Duration => (l.info.end_time - l.info.start_time).to_string(),
            SortKey::Indices => l.info.indices.len().to_string(),
            SortKey::Shards => l.info.total_shards.to_string(),
            SortKey::FailedShards => l.info.failed_shards().to_string(),
            SortKey::Repository => l.repository.clone(),
        };
        After { value, repo_name: l.repository.clone(), snapshot_name: l.info.name.clone() }
    }

    /// After.toQueryParam (Base64.getUrlEncoder, padded)
    fn to_query_param(&self) -> String {
        base64_url_encode(format!("{},{},{}", self.value, self.repo_name, self.snapshot_name).as_bytes())
    }
}

const BASE64_URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn base64_url_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(BASE64_URL[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Base64.Decoder.decode as the URL decoder: its IllegalArgumentExceptions
fn base64_url_decode(s: &str) -> Result<Vec<u8>, EsException> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    let mut bits = 0u32;
    let mut shift = 18i32;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'=' {
            // padding: "xx==" or "xxx=" only
            if shift == 6 && (i + 1 == bytes.len() || bytes[i + 1] != b'=') || shift == 18 {
                return Err(EsException::illegal_argument("Input byte array has wrong 4-byte ending unit"));
            }
            i += if shift == 6 { 2 } else { 1 };
            if i < bytes.len() {
                return Err(EsException::illegal_argument(format!("Input byte array has incorrect ending byte at {i}")));
            }
            break;
        }
        let v = match BASE64_URL.iter().position(|&c| c == b) {
            Some(v) => v as u32,
            None => return Err(EsException::illegal_argument(format!("Illegal base64 character {:x}", b as i8))),
        };
        bits |= v << shift;
        shift -= 6;
        if shift < 0 {
            out.extend_from_slice(&[(bits >> 16) as u8, (bits >> 8) as u8, bits as u8]);
            bits = 0;
            shift = 18;
        }
        i += 1;
    }
    match shift {
        6 => out.push((bits >> 16) as u8),
        0 => out.extend_from_slice(&[(bits >> 16) as u8, (bits >> 8) as u8]),
        12 => return Err(EsException::illegal_argument("Last unit does not have enough valid bits")),
        _ => {}
    }
    Ok(out)
}

/// GetSnapshotsRequest as RestGetSnapshotsAction builds it.
#[derive(Debug, Clone)]
pub(crate) struct GetSnapshotsRequest {
    pub repositories: Vec<String>,
    pub snapshots: Vec<String>,
    pub ignore_unavailable: bool,
    pub verbose: bool,
    pub sort: SortKey,
    pub size: i32,
    pub offset: i32,
    pub after: Option<After>,
    pub from_sort_value: Option<String>,
    pub policies: Vec<String>,
    pub ascending: bool,
    pub include_index_names: bool,
    pub states: Vec<SnapshotState>,
}

impl GetSnapshotsRequest {
    pub(crate) fn new(repositories: Vec<String>) -> GetSnapshotsRequest {
        GetSnapshotsRequest {
            repositories,
            snapshots: Vec::new(),
            ignore_unavailable: false,
            verbose: true,
            sort: SortKey::StartTime,
            size: NO_LIMIT,
            offset: 0,
            after: None,
            from_sort_value: None,
            policies: Vec::new(),
            ascending: true,
            include_index_names: true,
            states: ALL_STATES.to_vec(),
        }
    }

    /// GetSnapshotsRequest.validate
    fn validate(&self) -> Result<(), EsException> {
        let mut errors = Vec::new();
        if self.repositories.is_empty() {
            errors.push("repositories are missing");
        }
        if self.size == 0 || self.size < NO_LIMIT {
            errors.push("size must be -1 or greater than 0");
        }
        if self.offset < 0 {
            errors.push("offset must be non-negative");
        }
        if !self.verbose {
            if self.sort != SortKey::StartTime {
                errors.push("can't use non-default sort with verbose=false");
            }
            if self.size > 0 {
                errors.push("can't use size limit with verbose=false");
            }
            if self.offset > 0 {
                errors.push("can't use offset with verbose=false");
            }
            if self.after.is_some() {
                errors.push("can't use after with verbose=false");
            }
            if !self.ascending {
                errors.push("can't use non-default sort order with verbose=false");
            }
            if !self.policies.is_empty() {
                errors.push("can't use slm policy filter with verbose=false");
            }
            if self.from_sort_value.is_some() {
                errors.push("can't use from_sort_value with verbose=false");
            }
        } else if self.offset > 0 {
            if self.after.is_some() {
                errors.push("can't use after and offset simultaneously");
            }
        } else if self.after.is_some() && self.from_sort_value.is_some() {
            errors.push("can't use after and from_sort_value simultaneously");
        }
        if self.states.is_empty() {
            errors.push("states is empty");
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(EsException::validation(&errors.into_iter().map(String::from).collect::<Vec<_>>()))
        }
    }
}

/// A SnapshotInfo with its repository. `version` and `state` are None for
/// one built from the repository data alone (verbose=false), as
/// `new SnapshotInfo(snapshot, indices, [], [], state)` leaves them.
#[derive(Debug, Clone)]
pub(crate) struct Listed {
    pub repository: String,
    pub info: SnapshotInfo,
    pub version: Option<i32>,
    pub state: Option<SnapshotState>,
}

/// GetSnapshotsResponse
pub(crate) struct GetSnapshotsResponse {
    pub snapshots: Vec<Listed>,
    pub next: Option<String>,
    pub total: i32,
    pub remaining: i32,
}

/// SnapshotNamePredicate
enum NamePredicate {
    MatchAll,
    MatchCurrentOnly,
    Patterns { include_current: bool, includes: Vec<String>, excludes: Vec<String>, required: Vec<String> },
}

impl NamePredicate {
    fn for_snapshots(ignore_unavailable: bool, snapshots: &[String]) -> NamePredicate {
        if is_match_all(snapshots) {
            return NamePredicate::MatchAll;
        }
        if snapshots.len() == 1 && snapshots[0].eq_ignore_ascii_case(CURRENT_SNAPSHOT) {
            return NamePredicate::MatchCurrentOnly;
        }
        let mut includes = Vec::new();
        let mut excludes = Vec::new();
        let mut required: Vec<String> = Vec::new();
        let mut seen_current = false;
        let mut seen_wildcard = false;
        for snapshot in snapshots {
            if seen_wildcard && snapshot.len() > 1 && snapshot.starts_with('-') {
                excludes.push(snapshot[1..].to_string());
            } else if is_simple_match_pattern(snapshot) {
                seen_wildcard = true;
                includes.push(snapshot.clone());
            } else if snapshot.eq_ignore_ascii_case(CURRENT_SNAPSHOT) {
                seen_current = true;
                seen_wildcard = true;
            } else {
                if !ignore_unavailable && !required.contains(snapshot) {
                    required.push(snapshot.clone());
                }
                includes.push(snapshot.clone());
            }
        }
        NamePredicate::Patterns { include_current: seen_current, includes, excludes, required }
    }

    fn test(&self, name: &str, is_current: bool) -> bool {
        match self {
            NamePredicate::MatchAll => true,
            NamePredicate::MatchCurrentOnly => is_current,
            NamePredicate::Patterns { include_current, includes, excludes, .. } => {
                ((*include_current && is_current) || includes.iter().any(|p| glob_match(p, name)))
                    && !excludes.iter().any(|p| glob_match(p, name))
            }
        }
    }

    fn required_names(&self) -> &[String] {
        match self {
            NamePredicate::Patterns { required, .. } => required,
            _ => &[],
        }
    }
}

/// SlmPolicyPredicate
struct PolicyPredicate {
    includes: Vec<String>,
    excludes: Vec<String>,
    match_without_policy: bool,
}

impl PolicyPredicate {
    fn for_policies(policies: &[String]) -> Option<PolicyPredicate> {
        if policies.is_empty() {
            return None;
        }
        let mut includes = Vec::new();
        let mut excludes = Vec::new();
        let mut seen_wildcard = false;
        let mut match_without_policy = false;
        for p in policies {
            if seen_wildcard && p.len() > 1 && p.starts_with('-') {
                excludes.push(p[1..].to_string());
            } else {
                if is_simple_match_pattern(p) {
                    seen_wildcard = true;
                } else if p == NO_POLICY_PATTERN {
                    match_without_policy = true;
                }
                includes.push(p.clone());
            }
        }
        Some(PolicyPredicate { includes, excludes, match_without_policy })
    }

    fn test(&self, policy: &str) -> bool {
        if policy.is_empty() {
            return self.match_without_policy;
        }
        self.includes.iter().any(|p| glob_match(p, policy)) && !self.excludes.iter().any(|p| glob_match(p, policy))
    }
}

/// PreflightFilterResult
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Preflight {
    Include,
    Exclude,
    Inconclusive,
}

/// FromSortValuePredicates (with Long.parseLong / Integer.parseInt of the
/// value, whose NumberFormatException fails the request)
enum FromSortValue {
    MatchAll,
    StartTime(i64),
    Name(String),
    Duration(i64),
    Indices(i32),
    Shards(i32),
    FailedShards(i32),
}

fn parse_long(s: &str) -> Result<i64, EsException> {
    java_parse_long(s).ok_or_else(|| number_format(s))
}

fn parse_int(s: &str) -> Result<i32, EsException> {
    java_parse_long(s).and_then(|n| i32::try_from(n).ok()).ok_or_else(|| number_format(s))
}

impl FromSortValue {
    fn new(value: Option<&str>, sort: SortKey) -> Result<FromSortValue, EsException> {
        let Some(v) = value else { return Ok(FromSortValue::MatchAll) };
        Ok(match sort {
            SortKey::StartTime => FromSortValue::StartTime(parse_long(v)?),
            SortKey::Name => FromSortValue::Name(v.to_string()),
            SortKey::Duration => FromSortValue::Duration(parse_long(v)?),
            SortKey::Indices => FromSortValue::Indices(parse_int(v)?),
            // already handled by skipping repositories
            SortKey::Repository => FromSortValue::MatchAll,
            SortKey::Shards => FromSortValue::Shards(parse_int(v)?),
            SortKey::FailedShards => FromSortValue::FailedShards(parse_int(v)?),
        })
    }

    /// the preflight test over the repository data
    fn test_id(&self, id: &SnapshotId, data: &RepositoryData, asc: bool) -> Preflight {
        let cmp = |after: i64, v: i64| {
            if (asc && after <= v) || (!asc && after >= v) {
                Preflight::Include
            } else {
                Preflight::Exclude
            }
        };
        match self {
            FromSortValue::MatchAll => Preflight::Include,
            FromSortValue::Shards(_) | FromSortValue::FailedShards(_) => Preflight::Inconclusive,
            FromSortValue::StartTime(after) => match data.details.get(&id.uuid).map(|d| d.start_time_millis) {
                None | Some(-1) => Preflight::Inconclusive,
                Some(start) => cmp(*after, start),
            },
            FromSortValue::Duration(after) => match data.details.get(&id.uuid) {
                Some(d) if d.start_time_millis != -1 && d.end_time_millis != -1 => {
                    cmp(*after, d.end_time_millis - d.start_time_millis)
                }
                _ => Preflight::Inconclusive,
            },
            FromSortValue::Name(from) => {
                let c = java_compare(from, &id.name);
                if (asc && c != Ordering::Greater) || (!asc && c != Ordering::Less) {
                    Preflight::Include
                } else {
                    Preflight::Exclude
                }
            }
            FromSortValue::Indices(after) => {
                let count = data.indices.iter().filter(|i| i.snapshots.contains(&id.uuid)).count() as i64;
                cmp(*after as i64, count)
            }
        }
    }

    /// the test over the loaded SnapshotInfo
    fn test_info(&self, info: &SnapshotInfo, asc: bool) -> bool {
        let by = |after: i64, v: i64| if asc { after <= v } else { after >= v };
        match self {
            FromSortValue::StartTime(after) => by(*after, info.start_time),
            FromSortValue::Duration(after) => by(*after, info.end_time - info.start_time),
            FromSortValue::Shards(after) => by(*after as i64, info.total_shards as i64),
            FromSortValue::FailedShards(after) => by(*after as i64, info.failed_shards() as i64),
            _ => true,
        }
    }
}

/// String.compareTo: by UTF-16 code units
fn java_compare(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// AfterPredicates
fn after_matches(after: &After, sort: SortKey, asc: bool, l: &Listed) -> Result<bool, EsException> {
    let compare_name = || java_compare(&after.snapshot_name, &l.info.name).then_with(|| java_compare(&after.repo_name, &l.repository));
    let compare_repository =
        || java_compare(&after.repo_name, &l.repository).then_with(|| java_compare(&after.snapshot_name, &l.info.name));
    let long_value = |v: i64| -> Result<bool, EsException> {
        let after_val = parse_long(&after.value)?;
        Ok(if asc {
            after_val < v || (after_val == v && compare_name() == Ordering::Less)
        } else {
            after_val > v || (after_val == v && compare_name() == Ordering::Greater)
        })
    };
    let wanted = if asc { Ordering::Less } else { Ordering::Greater };
    match sort {
        SortKey::StartTime => long_value(l.info.start_time),
        SortKey::Name => Ok(compare_name() == wanted),
        SortKey::Duration => long_value(l.info.end_time - l.info.start_time),
        SortKey::Indices => long_value(l.info.indices.len() as i64),
        SortKey::Shards => long_value(l.info.total_shards as i64),
        SortKey::FailedShards => long_value(l.info.failed_shards() as i64),
        SortKey::Repository => Ok(compare_repository() == wanted),
    }
}

/// SnapshotSortKey's comparator, then the snapshot id (its name)
fn compare(sort: SortKey, a: &Listed, b: &Listed) -> Ordering {
    let key = match sort {
        SortKey::StartTime => a.info.start_time.cmp(&b.info.start_time),
        SortKey::Name => java_compare(&a.info.name, &b.info.name),
        SortKey::Duration => (a.info.end_time - a.info.start_time).cmp(&(b.info.end_time - b.info.start_time)),
        SortKey::Indices => a.info.indices.len().cmp(&b.info.indices.len()),
        SortKey::Shards => a.info.total_shards.cmp(&b.info.total_shards),
        SortKey::FailedShards => a.info.failed_shards().cmp(&b.info.failed_shards()),
        SortKey::Repository => java_compare(&a.repository, &b.repository),
    };
    key.then_with(|| java_compare(&a.info.name, &b.info.name))
}

/// SnapshotInfo(snapshot, indices, [], [], state): what the repository
/// data alone tells (verbose=false)
fn basic_info(id: &SnapshotId, indices: Vec<String>) -> SnapshotInfo {
    SnapshotInfo {
        name: id.name.clone(),
        uuid: id.uuid.clone(),
        version_id: 0,
        indices,
        data_streams: Vec::new(),
        state: SnapshotState::InProgress,
        reason: None,
        include_global_state: None,
        user_metadata: None,
        start_time: 0,
        end_time: 0,
        total_shards: 0,
        successful_shards: 0,
        shard_failures: Vec::new(),
        feature_states: Vec::new(),
        index_details: Vec::new(),
    }
}

/// TransportGetSnapshotsAction.masterOperation and GetSnapshotsOperation
pub(crate) fn get_snapshots(node: &Node, request: &GetSnapshotsRequest) -> Result<GetSnapshotsResponse, EsException> {
    request.validate()?;
    let repos = node.indices_service().map(|s| s.repositories()).unwrap_or_else(|_| Ok(Vec::new()))?;
    let names: Vec<&str> = repos.iter().map(|r| r.name.as_str()).collect();
    let (found, missing) = resolve_repositories(&names, &request.repositories);
    if !missing.is_empty() {
        return Err(repository_missing(&missing.join(", ")));
    }
    let resolved: Vec<&RepositoryMetadata> = found.into_iter().map(|i| &repos[i]).collect();
    let asc = request.ascending;
    let name_predicate = NamePredicate::for_snapshots(request.ignore_unavailable, &request.snapshots);
    let from_sort_value = FromSortValue::new(request.from_sort_value.as_deref(), request.sort)?;
    let policy_predicate = PolicyPredicate::for_policies(&request.policies);
    // AfterPredicates.forAfter parses a numeric cursor value up front
    if let Some(after) = &request.after {
        if !matches!(request.sort, SortKey::Name | SortKey::Repository) {
            parse_long(&after.value)?;
        }
    }
    let match_all_completed_states = [SnapshotState::Success, SnapshotState::Failed, SnapshotState::Partial]
        .iter()
        .all(|s| request.states.contains(s));

    // matchesPredicates(SnapshotInfo)
    let matches_info = |l: &Listed| -> bool {
        if !from_sort_value.test_info(&l.info, asc) {
            return false;
        }
        if let Some(state) = l.state {
            if !request.states.contains(&state) {
                return false;
            }
        }
        match &policy_predicate {
            None => true,
            Some(p) => {
                let policy = l
                    .info
                    .user_metadata
                    .as_ref()
                    .and_then(|m| m.get(POLICY_ID_METADATA_FIELD))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                p.test(policy)
            }
        }
    };
    // matchesPredicates(SnapshotId, RepositoryData)
    let preflight = |id: &SnapshotId, data: &RepositoryData| -> Preflight {
        let from = from_sort_value.test_id(id, data, asc);
        if from == Preflight::Exclude {
            return Preflight::Exclude;
        }
        if match_all_completed_states && policy_predicate.is_none() {
            return from;
        }
        let Some(details) = data.details.get(&id.uuid) else { return Preflight::Inconclusive };
        let states = if match_all_completed_states {
            Preflight::Include
        } else {
            match details.state.and_then(SnapshotState::from_value) {
                None => Preflight::Inconclusive,
                Some(s) if request.states.contains(&s) => Preflight::Include,
                Some(_) => Preflight::Exclude,
            }
        };
        if states == Preflight::Exclude {
            return Preflight::Exclude;
        }
        let policy = match (&policy_predicate, &details.slm_policy) {
            (None, _) => Preflight::Include,
            (Some(_), None) => Preflight::Inconclusive,
            (Some(p), Some(policy)) => {
                if p.test(policy) {
                    Preflight::Include
                } else {
                    Preflight::Exclude
                }
            }
        };
        if policy == Preflight::Exclude {
            return Preflight::Exclude;
        }
        if [from, states, policy].contains(&Preflight::Inconclusive) {
            Preflight::Inconclusive
        } else {
            Preflight::Include
        }
    };

    let mut total = 0;
    let mut collected: Vec<Listed> = Vec::new();
    for meta in resolved {
        // skipRepository: ?from_sort_value when sorting by repository
        if request.sort == SortKey::Repository {
            if let Some(from) = &request.from_sort_value {
                let c = java_compare(from, &meta.name);
                if (asc && c == Ordering::Greater) || (!asc && c == Ordering::Less) {
                    continue;
                }
            }
        }
        // maybeGetRepositoryData: none needed for in-progress snapshots only
        if matches!(name_predicate, NamePredicate::MatchCurrentOnly) {
            continue;
        }
        let repo = create_repository(node, meta)
            .and_then(|repo| get_repository_data(node, meta, &repo).map(|data| (repo, data)))
            .map_err(|e| repository(Some(&meta.name), "cannot retrieve snapshots list from this repository", Some(e)));
        let (repo, data) = repo?;
        // ensureRequiredNamesPresent: the first unmatched name of a HashSet
        let mut unmatched = core_codec_lucene::java_hash::JavaHashSet::new();
        for n in name_predicate.required_names() {
            if data.snapshot_named(n).is_none() {
                unmatched.insert(n);
            }
        }
        if let Some(first) = unmatched.iter().next() {
            return Err(EsException::new("snapshot_missing_exception", format!("[{}:{first}] is missing", meta.name), 404));
        }
        let candidates: Vec<&SnapshotId> = data
            .snapshots
            .iter()
            .filter(|id| name_predicate.test(&id.name, false) && preflight(id, &data) != Preflight::Exclude)
            .collect();
        for id in candidates {
            let listed = if request.verbose {
                match repo.snapshot_info(id) {
                    Ok(info) => {
                        let state = Some(info.state);
                        let version = Some(info.version_id);
                        Listed { repository: meta.name.clone(), info, version, state }
                    }
                    Err(_) if request.ignore_unavailable => continue,
                    Err(e) => return Err(e),
                }
            } else {
                // getIndicesLookup: the indices whose snapshots include it
                let indices = if request.include_index_names {
                    data.indices.iter().filter(|i| i.snapshots.contains(&id.uuid)).map(|i| i.name.clone()).collect()
                } else {
                    Vec::new()
                };
                let state = data.details.get(&id.uuid).and_then(|d| d.state).and_then(SnapshotState::from_value);
                Listed { repository: meta.name.clone(), info: basic_info(id, indices), version: None, state }
            };
            if matches_info(&listed) {
                total += 1;
                let keep = match &request.after {
                    None => true,
                    Some(after) => after_matches(after, request.sort, asc, &listed)?,
                };
                if keep {
                    let mut listed = listed;
                    // maybeWithoutIndices
                    if !request.include_index_names {
                        listed.info.indices.clear();
                    }
                    collected.push(listed);
                }
            }
        }
    }
    // SnapshotInfoCollector
    collected.sort_by(|a, b| {
        let c = compare(request.sort, a, b);
        if asc {
            c
        } else {
            c.reverse()
        }
    });
    let offset = request.offset as usize;
    let (page, remaining) = if request.size == NO_LIMIT {
        (collected.into_iter().skip(offset).collect::<Vec<_>>(), 0)
    } else {
        let capacity = offset + request.size as usize;
        let remaining = collected.len().saturating_sub(capacity) as i32;
        (collected.into_iter().take(capacity).skip(offset).collect::<Vec<_>>(), remaining)
    };
    let next = if remaining > 0 { page.last().map(|l| After::from_listed(l, request.sort).to_query_param()) } else { None };
    Ok(GetSnapshotsResponse { snapshots: page, next, total, remaining })
}

/// The response parameters SnapshotInfo.toXContentExternal reads.
pub(crate) struct RenderParams {
    pub verbose: bool,
    pub include_repository: bool,
    pub index_names: bool,
    pub index_details: bool,
}

/// SnapshotInfo.toXContentExternal
pub(crate) fn render_snapshot(b: &mut XContentBuilder, l: &Listed, p: &RenderParams) {
    let info = &l.info;
    b.start_object(None);
    b.field_str("snapshot", &info.name);
    b.field_str("uuid", &info.uuid);
    if p.include_repository && l.repository != "_na_" {
        b.field_str("repository", &l.repository);
    }
    if let Some(v) = l.version {
        b.field_i64("version_id", v as i64);
        b.field_str("version", &crate::index_versions::to_release_version(v));
    }
    if p.index_names {
        b.start_array("indices");
        for i in &info.indices {
            b.value_str(i);
        }
        b.end_array();
    }
    if p.index_details && !info.index_details.is_empty() {
        // Map.copyOf: a per-JVM salted order in Elasticsearch, a HashMap's
        // here
        let keys: Vec<&str> = info.index_details.iter().map(|(k, _)| k.as_str()).collect();
        b.start_object(Some("index_details"));
        for i in core_codec_lucene::java_hash::hash_map_order(&keys) {
            let (index, d) = &info.index_details[i];
            b.start_object(Some(index));
            b.field_i64("shard_count", d.shard_count as i64);
            b.human_readable_bytes("size_in_bytes", "size", d.size_in_bytes);
            b.field_i64("max_segments_per_shard", d.max_segments_per_shard as i64);
            b.end_object();
        }
        b.end_object();
    }
    b.start_array("data_streams");
    for d in &info.data_streams {
        b.value_str(d);
    }
    b.end_array();
    if let Some(g) = info.include_global_state {
        b.field_bool("include_global_state", g);
    }
    if let Some(m) = &info.user_metadata {
        // Map.copyOf of the HashMap read from the blob: the top level
        // iterates in a per-JVM salted order in Elasticsearch, the nested
        // maps in their HashMap order; a HashMap's order throughout here
        let ordered = crate::admin::java_hash_map_order(Value::Object(m.clone()));
        b.field_raw("metadata", &serde_json::to_string(&ordered).unwrap_or_default());
    }
    if p.verbose || l.state.is_some() {
        match l.state {
            Some(s) => b.field_str("state", s.name()),
            None => b.field_null("state"),
        };
    }
    if let Some(r) = &info.reason {
        b.field_str("reason", r);
    }
    if p.verbose || info.start_time != 0 {
        b.field_str("start_time", &crate::aggs::format_date_millis(info.start_time));
        b.field_i64("start_time_in_millis", info.start_time);
    }
    if p.verbose || info.end_time != 0 {
        b.field_str("end_time", &crate::aggs::format_date_millis(info.end_time));
        b.field_i64("end_time_in_millis", info.end_time);
        b.human_readable_time_millis("duration_in_millis", "duration", (info.end_time - info.start_time).max(0));
    }
    if p.verbose || !info.shard_failures.is_empty() {
        b.start_array("failures");
        for f in &info.shard_failures {
            b.start_object(None);
            b.field_str("index", &f.index);
            b.field_str("index_uuid", &f.index_uuid);
            b.field_i64("shard_id", f.shard_id as i64);
            match &f.reason {
                Some(r) => b.field_str("reason", r),
                None => b.field_null("reason"),
            };
            if let Some(n) = &f.node_id {
                b.field_str("node_id", n);
            }
            b.field_str("status", &f.status);
            b.end_object();
        }
        b.end_array();
    }
    if p.verbose || info.total_shards != 0 {
        b.start_object(Some("shards"));
        b.field_i64("total", info.total_shards as i64);
        b.field_i64("failed", info.failed_shards() as i64);
        b.field_i64("successful", info.successful_shards as i64);
        b.end_object();
    }
    if p.verbose || !info.feature_states.is_empty() {
        b.start_array("feature_states");
        for f in &info.feature_states {
            b.start_object(None);
            b.field_str("feature_name", &f.feature_name);
            b.start_array("indices");
            for i in &f.indices {
                b.value_str(i);
            }
            b.end_array();
            b.end_object();
        }
        b.end_array();
    }
    b.end_object();
}

/// RestGetSnapshotsAction: GET /_snapshot/{repository}/{snapshot}
pub fn get_snapshots_action(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let repositories = split_string_by_comma(&req.param("repository").unwrap_or_default());
    let snapshots = split_string_by_comma(&req.param("snapshot").unwrap_or_default());
    let _master_timeout = req.param_as_time("master_timeout")?;
    let mut r = GetSnapshotsRequest::new(repositories);
    r.snapshots = snapshots;
    r.ignore_unavailable = req.param_as_bool("ignore_unavailable", false)?;
    r.verbose = req.param_as_bool("verbose", true)?;
    r.sort = SortKey::of(&req.param("sort").unwrap_or_else(|| "start_time".to_string()))?;
    if let Some(size) = req.param_as_int("size")? {
        r.size = size;
    }
    if let Some(offset) = req.param_as_int("offset")? {
        r.offset = offset;
    }
    if let Some(after) = req.param("after") {
        r.after = Some(After::decode(&after)?);
    }
    r.from_sort_value = req.param("from_sort_value");
    r.policies = split_string_by_comma(&req.param("slm_policy_filter").unwrap_or_default());
    // SortOrder.fromString: valueOf(op.toUpperCase(Locale.ROOT))
    let order = req.param("order").unwrap_or_else(|| "asc".to_string());
    r.ascending = match order.to_uppercase().as_str() {
        "ASC" => true,
        "DESC" => false,
        other => {
            return Err(EsException::illegal_argument(format!(
                "No enum constant org.elasticsearch.search.sort.SortOrder.{other}"
            )))
        }
    };
    r.include_index_names = req.param_as_bool("index_names", true)?;
    match req.param("state") {
        None => {}
        Some(s) if s.trim().is_empty() => {
            return Err(EsException::illegal_argument("[state] parameter must not be empty"));
        }
        Some(s) => {
            // String.split(","): trailing empty strings are dropped
            let mut names: Vec<&str> = s.split(',').collect();
            while names.len() > 1 && names.last() == Some(&"") {
                names.pop();
            }
            let mut states = Vec::new();
            for name in names {
                let state = SnapshotState::from_name(name).ok_or_else(|| {
                    EsException::illegal_argument(format!("No enum constant org.elasticsearch.snapshots.SnapshotState.{name}"))
                })?;
                if !states.contains(&state) {
                    states.push(state);
                }
            }
            r.states = states;
        }
    }
    // the response parameters, read while rendering
    let include_repository = req.param("include_repository");
    let index_details = req.param("index_details");
    req.finish_prepare()?;
    let response = get_snapshots(node, &r)?;
    // read by each SnapshotInfo as it renders: a value that does not
    // parse fails only when there is one (DIVERGENCES D-0063)
    let params = if response.snapshots.is_empty() {
        RenderParams { verbose: r.verbose, include_repository: true, index_names: r.include_index_names, index_details: false }
    } else {
        RenderParams {
            verbose: r.verbose,
            include_repository: value_as_bool(include_repository.as_deref(), true)?,
            index_names: r.include_index_names,
            index_details: value_as_bool(index_details.as_deref(), false)?,
        }
    };
    let mut b = XContentBuilder::new(req.human());
    b.start_object(None);
    b.start_array("snapshots");
    for l in &response.snapshots {
        render_snapshot(&mut b, l, &params);
    }
    b.end_array();
    if let Some(next) = &response.next {
        b.field_str("next", next);
    }
    b.field_i64("total", response.total as i64);
    b.field_i64("remaining", response.remaining as i64);
    b.end_object();
    Ok(Response::json(200, b.into_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn after_cursors_round_trip() {
        let a = After { value: "5".into(), repo_name: "r".into(), snapshot_name: "s1".into() };
        let q = a.to_query_param();
        assert_eq!(q, "NSxyLHMx");
        assert_eq!(After::decode(&q).unwrap(), a);
        assert_eq!(base64_url_encode(b"ab"), "YWI=");
        assert_eq!(base64_url_decode("YWI=").unwrap(), b"ab");
        assert_eq!(base64_url_decode("YWI").unwrap(), b"ab");
        assert!(After::decode("YWI=").unwrap_err().reason.starts_with("invalid ?after parameter"));
        assert_eq!(base64_url_decode("a.b").unwrap_err().reason, "Illegal base64 character 2e");
    }

    #[test]
    fn name_predicates_follow_wildcards_and_exclusions() {
        let p = NamePredicate::for_snapshots(false, &["s*".into(), "-s2".into(), "x".into()]);
        assert!(p.test("s1", false));
        assert!(!p.test("s2", false));
        assert!(p.test("x", false));
        assert_eq!(p.required_names(), ["x".to_string()]);
        assert!(matches!(NamePredicate::for_snapshots(false, &["_CURRENT".into()]), NamePredicate::MatchCurrentOnly));
        assert!(matches!(NamePredicate::for_snapshots(false, &["_all".into()]), NamePredicate::MatchAll));
    }
}
