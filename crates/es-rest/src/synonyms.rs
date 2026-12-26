// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   synonyms/SynonymsManagementAPIService.java (the system index descriptor and every operation)
//   synonyms/SynonymRule.java (fromXContent, validate, split), synonyms/SynonymSetSummary.java
//   action/synonyms/{PutSynonymsAction,PutSynonymRuleAction,GetSynonymsAction,GetSynonymRuleAction,
//     GetSynonymsSetsAction,DeleteSynonymsAction,DeleteSynonymRuleAction}.java (requests, validation)
//   action/synonyms/{AbstractSynonymsPagedResultAction,SynonymUpdateResponse}.java and the
//     Transport*Action.java of each API
//   rest/action/synonyms/Rest*.java (routes and parameters)
//   action/admin/indices/analyze/{TransportReloadAnalyzersAction,ReloadAnalyzersResponse,
//     ReloadAnalyzersRequest}.java, rest/action/admin/indices/RestReloadAnalyzersAction.java
//   rest/action/RestActions.java (buildBroadcastShardsHeader),
//     action/support/DefaultShardOperationFailedException.java (toXContent)
//   indices/IndicesService.java (the beforeIndexShardRecovery listener)
//   action/support/broadcast/node/TransportBroadcastByNodeAction.java (shard counts)
//   action/admin/indices/create/AutoCreateAction.java (buildSystemIndexUpdateRequest)
//   indices/SystemIndexDescriptor.java (DEFAULT_SETTINGS)
// and libs/x-content/src/main/java/org/elasticsearch/xcontent/{ObjectParser,AbstractObjectParser,
//   ConstructingObjectParser}.java (token order, error locations and wrappers of the body parsers)
//
// The synonyms management APIs. Synonym sets live in the `.synonyms-2`
// system index (alias `.synonyms`), which the first write creates from its
// descriptor: one document per set (_id: the set) and one per rule (_id:
// set|rule). Each operation sends this node the searches, gets and writes
// Elasticsearch's service sends with the "synonyms" origin, so the index
// holds the same documents and answers the same reads.
//
// Equivalent translations (same responses, same documents):
// - DeleteByQuery (a scroll over the refreshed view in batches of 1000,
//   bulk deletes, a refresh once anything was deleted) is a search_after
//   walk on _doc over that view: the deletes refresh nothing until the end.
// - getSynonymsSets' terms aggregation with a filters sub-aggregation
//   counting rules is two terms aggregations (all objects, then rules
//   only): the filters aggregation is not ported.
// - The wait for a green `.synonyms` (30s) before analyzers reload: the
//   index is green as soon as this node created it.
// - Analyzer reloads: TransportReloadAnalyzersAction's shard operation runs
//   once per index (one copy per node per index; an unassigned replica
//   counts as an unavailable copy).
// - The rules a synonym filter reads (getSynonymSetRules over a point in
//   time): searches of the one-shard index sorted by rule id then _doc
//   (the _shard_doc tiebreak of a single shard), paged with search_after,
//   the fields read from _source (the values fetched fields give).
//
// JVM artifacts: the listener chains, the point in time kept open across
// the pages, and the futures a synonym filter blocks on.

use std::collections::BTreeMap;
use std::sync::Arc;

use es_codec::index_metadata::AliasMetadata;
use es_data::analysis::{AnalysisError, SynonymSetsReader};
use es_data::json::{parse as parse_json, JVal, Node as JNode};
use es_index::engine::DocResult;
use es_index::errors::EsException;
use es_index::indices::{CreateIndexRequest, IndexService, ShardStartHook};
use es_index::settings::SettingRaw;
use serde_json::{json, Value};

use crate::action::{Node, Resolved};
use crate::documents::{execute_writes, shard_get, ActiveShardWait, ItemOutcome, RefreshPolicy, WriteItem, MATCH_ANY, VersionType};
use crate::http::Response;
use crate::indices_options::IndicesOptions;
use crate::json::string;
use crate::resolver::{concrete_index_names, Project};
use crate::rest::RestRequest;

/// SynonymsManagementAPIService.SYNONYMS_ORIGIN
const ORIGIN: &str = "synonyms";
/// SYNONYMS_INDEX_CONCRETE_NAME, SYNONYMS_ALIAS_NAME, SYNONYMS_INDEX_FORMAT
const INDEX: &str = ".synonyms-2";
const ALIAS: &str = ".synonyms";
const INDEX_FORMAT: &str = "2";
const SET_FIELD: &str = "synonyms_set";
const SYNONYMS_FIELD: &str = "synonyms";
const ID_FIELD: &str = "id";
const TYPE_FIELD: &str = "type";
const RULE_TYPE: &str = "synonym_rule";
const SET_TYPE: &str = "synonym_set";
const RULE_ID_SEPARATOR: &str = "|";
const MAX_SYNONYMS_SETS: usize = 10_000;
const BULK_CHUNK_SIZE: usize = 10_000;
/// SYNONYMS_INDEX_MAPPINGS_VERSION
const MAPPINGS_VERSION: i64 = 1;
/// AbstractSynonymsPagedResultAction.Request.MAX_SYNONYMS_RESULTS
const MAX_SYNONYMS_RESULTS: i64 = 10_000;
/// AbstractBulkByScrollRequest.DEFAULT_SCROLL_SIZE
const DELETE_BATCH_SIZE: usize = 1000;
/// Build.current().version(): the version this node states
const BUILD_VERSION: &str = "9.6.0";
/// SynonymsManagementAPIService.PIT_BATCH_SIZE
const PIT_BATCH_SIZE: usize = 10_000;

/// A synonym rule (SynonymRule): its id defaults to a base64 UUID.
#[derive(Debug, Clone, PartialEq)]
struct Rule {
    id: String,
    synonyms: String,
}

impl Rule {
    /// SynonymRule.validate (adopted from Lucene's SolrSynonymParser): the
    /// error, if the rule is not valid.
    fn validate(&self) -> Option<String> {
        let s = &self.synonyms;
        if s.is_empty() {
            return Some("[synonyms] field can't be empty".into());
        }
        let incorrect = || Some(format!("Incorrect syntax for [synonyms]: [{s}]"));
        let blank = |parts: &[String]| parts.iter().any(|p| p.trim_matches(|c: char| c <= ' ').is_empty());
        let sides = split(s, "=>");
        if sides.len() > 1 {
            if sides.len() != 2 {
                return Some(format!("More than one explicit mapping specified in the same synonyms rule: [{s}]"));
            }
            if blank(&split(&sides[0], ",")) || blank(&split(&sides[1], ",")) {
                return incorrect();
            }
        } else if blank(&split(s, ",")) {
            return incorrect();
        }
        None
    }
}

/// SolrSynonymParser.split: the parts between separators, a backslash
/// escaping the next character (and kept), empty parts dropped.
fn split(s: &str, separator: &str) -> Vec<String> {
    let chars: Vec<char> = s.chars().collect();
    let sep: Vec<char> = separator.chars().collect();
    let mut list = Vec::new();
    let mut sb = String::new();
    let mut pos = 0;
    while pos < chars.len() {
        if chars[pos..].starts_with(&sep) {
            if !sb.is_empty() {
                list.push(std::mem::take(&mut sb));
            }
            pos += sep.len();
            continue;
        }
        let mut ch = chars[pos];
        pos += 1;
        if ch == '\\' {
            sb.push(ch);
            if pos >= chars.len() {
                break;
            }
            ch = chars[pos];
            pos += 1;
        }
        sb.push(ch);
    }
    if !sb.is_empty() {
        list.push(sb);
    }
    list
}

fn resource_not_found(reason: String) -> EsException {
    EsException::new("resource_not_found_exception", reason, 404)
}

fn set_not_found(set: &str) -> EsException {
    resource_not_found(format!("synonyms set [{set}] not found"))
}

/// DelegatingIndexNotFoundActionListener: a missing synonyms index is a
/// missing set.
fn index_not_found_as_set(set: &str) -> impl Fn(EsException) -> EsException + '_ {
    move |e| if e.error_type == "index_not_found_exception" { set_not_found(set) } else { e }
}

/// The JSON a request body read into: parse errors are
/// IllegalArgumentException("Failed to parse: <content>", cause).
fn failed_to_parse(content: &[u8], cause: EsException) -> EsException {
    EsException::illegal_argument(format!("Failed to parse: {}", String::from_utf8_lossy(content))).with_cause(cause)
}

fn xcontent_parse(location: String, reason: String) -> EsException {
    EsException::new("x_content_parse_exception", format!("[{location}] {reason}"), 400)
}

/// XContentHelper.createParser without a content type: a request without
/// a body
fn absent_body() -> EsException {
    EsException { null_reason: true, ..EsException::java("null_pointer_exception", "") }
}

/// The kind of a value's first token.
fn token_name(n: &JNode) -> &'static str {
    match &n.val {
        JVal::Null => "VALUE_NULL",
        JVal::Bool(_) => "VALUE_BOOLEAN",
        JVal::Num { .. } => "VALUE_NUMBER",
        JVal::Str(_) => "VALUE_STRING",
        JVal::Arr(_) => "START_ARRAY",
        JVal::Obj(_) => "START_OBJECT",
    }
}

/// The location of a field's name token.
fn key_location(v: &JNode) -> String {
    v.key.map_or_else(|| v.location(), |(line, column)| format!("{line}:{column}"))
}

/// An object parser failure, with the location of the token the parser
/// stands on when it fails (where ObjectParser's "failed to parse field"
/// wrapper points).
struct ParseFailure {
    error: EsException,
    at: String,
}

impl ParseFailure {
    fn new(at: String, error: EsException) -> Self {
        ParseFailure { error, at }
    }
}

/// SynonymRule.PARSER: the fields of the rule object `n` (the parser
/// `parser` names: "synonym_rule" in a set, "synonyms" as a rule body); `id`
/// a string or null (a null id draws a UUID), `synonyms` a required
/// string, no other field.
fn parse_rule_fields(n: &JNode, parser: &str, path_id: Option<&str>) -> Result<Rule, ParseFailure> {
    let JVal::Obj(fields) = &n.val else { unreachable!("called on objects") };
    let mut id: Option<Option<String>> = None;
    let mut synonyms: Option<String> = None;
    for (k, v) in fields {
        match (k.as_str(), &v.val) {
            // the unknown field parser points at the name; the parser
            // stands on the value
            ("id", _) if path_id.is_some() => {
                return Err(ParseFailure::new(v.location(), xcontent_parse(key_location(v), format!("[{parser}] unknown field [{k}]"))))
            }
            ("id", JVal::Str(s)) => id = Some(Some(s.clone())),
            ("id", JVal::Null) => id = Some(None),
            ("synonyms", JVal::Str(s)) => synonyms = Some(s.clone()),
            ("id" | "synonyms", _) => {
                let reason = format!("[{parser}] {k} doesn't support values of type: {}", token_name(v));
                return Err(ParseFailure::new(v.location(), xcontent_parse(v.location(), reason)));
            }
            _ => {
                return Err(ParseFailure::new(v.location(), xcontent_parse(key_location(v), format!("[{parser}] unknown field [{k}]"))))
            }
        }
    }
    // ConstructingObjectParser, once the object ends
    let Some(synonyms) = synonyms else {
        return Err(ParseFailure::new(n.end_location(), EsException::illegal_argument("Required [synonyms]")));
    };
    let id = match path_id {
        Some(p) => p.to_string(),
        None => id.flatten().unwrap_or_else(es_index::uuids::base64_uuid),
    };
    Ok(Rule { id, synonyms })
}

/// ObjectParser.parse on a parser that does not stand on an object: the
/// next token must start one. `next` is that token's value, None for the
/// end of the enclosing array (at `end`).
fn expect_start_object(parser: &str, next: Option<&JNode>, end: &str) -> ParseFailure {
    let (name, at) = match next {
        Some(n) => (token_name(n), n.location()),
        None => ("END_ARRAY", end.to_string()),
    };
    ParseFailure::new(at.clone(), xcontent_parse(at, format!("[{parser}] Expected START_OBJECT but was: {name}")))
}

/// The body of a put synonym rule request (PutSynonymRuleAction.Request).
fn parse_rule_body(content: &[u8], present: bool, rule_id: &str) -> Result<Rule, EsException> {
    if !present {
        return Err(failed_to_parse(content, absent_body()));
    }
    let root = parse_json(content).map_err(|e| failed_to_parse(content, crate::admin::body_parse_error(e)))?;
    if !matches!(root.val, JVal::Obj(_)) {
        return Err(failed_to_parse(content, expect_start_object("synonyms", Some(&root), "").error));
    }
    parse_rule_fields(&root, "synonyms", Some(rule_id)).map_err(|f| failed_to_parse(content, f.error))
}

/// PutSynonymsAction.Request: `{"synonyms_set": [rule, ...]}` (one rule
/// object stands for an array of one).
fn parse_rules(content: &[u8], present: bool) -> Result<Vec<Rule>, EsException> {
    if !present {
        return Err(failed_to_parse(content, absent_body()));
    }
    let root = parse_json(content).map_err(|e| failed_to_parse(content, crate::admin::body_parse_error(e)))?;
    let parse = || -> Result<Vec<Rule>, EsException> {
        let JVal::Obj(fields) = &root.val else {
            return Err(expect_start_object("synonyms_set", Some(&root), "").error);
        };
        let mut rules: Option<Vec<Rule>> = None;
        for (k, v) in fields {
            if k != SET_FIELD {
                return Err(xcontent_parse(key_location(v), format!("[synonyms_set] unknown field [{k}]")));
            }
            let wrap = |f: ParseFailure| {
                xcontent_parse(f.at, "[synonyms_set] failed to parse field [synonyms_set]".into()).with_cause(f.error)
            };
            let parsed = match &v.val {
                JVal::Obj(_) => vec![parse_rule_fields(v, "synonym_rule", None).map_err(wrap)?],
                JVal::Arr(items) => parse_rule_array(items, &v.end_location()).map_err(wrap)?,
                _ => {
                    let reason = format!("[synonyms_set] synonyms_set doesn't support values of type: {}", token_name(v));
                    return Err(xcontent_parse(v.location(), reason));
                }
            };
            rules = Some(parsed);
        }
        rules.ok_or_else(|| EsException::illegal_argument("Required [synonyms_set]"))
    };
    parse().map_err(|e| failed_to_parse(content, e))
}

/// AbstractObjectParser.parseArray with SynonymRule.fromXContent: each
/// element token that is an object, a value or null goes to the rule
/// parser. On a value the rule parser reads the next token as its object:
/// the next element when that is an object (parsed as the rule), else the
/// error. A nested array is an IllegalStateException.
fn parse_rule_array(items: &[JNode], end: &str) -> Result<Vec<Rule>, ParseFailure> {
    let mut rules = Vec::new();
    let mut i = 0;
    while i < items.len() {
        let item = &items[i];
        match &item.val {
            JVal::Obj(_) => rules.push(parse_rule_fields(item, "synonym_rule", None)?),
            JVal::Arr(_) => {
                return Err(ParseFailure::new(
                    item.location(),
                    EsException::java("illegal_state_exception", "expected value but got [START_ARRAY]"),
                ))
            }
            _ => {
                i += 1;
                match items.get(i) {
                    Some(next) if matches!(next.val, JVal::Obj(_)) => {
                        rules.push(parse_rule_fields(next, "synonym_rule", None)?)
                    }
                    next => return Err(expect_start_object("synonym_rule", next, end)),
                }
            }
        }
        i += 1;
    }
    Ok(rules)
}

/// The managed system index, when it exists.
fn synonyms_index(node: &Node) -> Option<Arc<IndexService>> {
    match node.resolve(INDEX) {
        Some(Resolved::Managed(svc)) => Some(svc),
        _ => None,
    }
}

/// SYNONYMS_DESCRIPTOR's mappings (SynonymsManagementAPIService.mappings).
fn mappings() -> Value {
    json!({"_doc": {
        "_meta": {"version": BUILD_VERSION, "managed_index_mappings_version": MAPPINGS_VERSION},
        "dynamic": "strict",
        "properties": {
            ID_FIELD: {"type": "keyword"},
            SYNONYMS_FIELD: {"type": "match_only_text"},
            SET_FIELD: {"type": "keyword"},
            TYPE_FIELD: {"type": "keyword"}
        }
    }})
}

/// AutoCreateAction for a write to `.synonyms`: the descriptor's primary
/// index with its settings (and index.hidden, SystemIndexDescriptor's
/// DEFAULT_SETTINGS), mappings and the hidden write alias, waiting for
/// all shard copies.
fn ensure_index(node: &Node) -> Result<(), EsException> {
    if synonyms_index(node).is_some() {
        return Ok(());
    }
    // the write named the alias: buildSystemIndexUpdateRequest keeps it
    // as the provided name
    let req = descriptor_request(ALIAS);
    let indices = node.indices_service()?;
    match indices.create_index(&req, &crate::aliases::validate_alias_filter, &|n: &str| Ok(n.to_string())) {
        // a concurrent write created it first
        Err(e) if e.error_type == "resource_already_exists_exception" => Ok(()),
        r => r.map(|_| ()),
    }
}

/// The synonyms descriptor's creation (buildManagedSystemIndexUpdateRequest):
/// its primary index with its settings, mappings and hidden write alias,
/// waiting for all shard copies; `provided_name` the name the request gave.
pub(crate) fn descriptor_request(provided_name: &str) -> CreateIndexRequest {
    let settings: BTreeMap<String, SettingRaw> = [
        ("index.number_of_shards", "1"),
        ("index.auto_expand_replicas", "0-1"),
        ("index.format", INDEX_FORMAT),
        ("index.hidden", "true"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), SettingRaw::Str(v.to_string())))
    .collect();
    CreateIndexRequest {
        name: INDEX.to_string(),
        provided_name: Some(provided_name.to_string()),
        settings,
        // the descriptor's mappings string, read into a java.util.HashMap
        mapping: Some(crate::admin::java_hash_map_order(mappings())),
        aliases: vec![(ALIAS.to_string(), AliasMetadata { write_index: Some(true), is_hidden: Some(true), ..Default::default() })],
        wait_for_active_shards: Some(-1),
        system: true,
        ..Default::default()
    }
}

/// The synonyms descriptor's primary index and alias
pub(crate) const PRIMARY_AND_ALIAS: (&str, &str) = (INDEX, ALIAS);

/// Java's AbstractCollection.toString of a HashSet of names: "[a, b]" in
/// the order the set iterates them.
fn hash_set_string(names: &[String]) -> String {
    let keys: Vec<&str> = names.iter().map(String::as_str).collect();
    let order = core_codec_lucene::java_hash::hash_map_order(&keys);
    format!("[{}]", order.into_iter().map(|i| keys[i]).collect::<Vec<_>>().join(", "))
}

/// A failure reading synonyms sets as a synonym filter sees it.
fn rules_failure(e: EsException) -> AnalysisError {
    AnalysisError::IllegalState(format!("synonyms sets could not be loaded: {}", e.reason))
}

/// getSynonymSetRules(Set, ignoreMissing) over this node's `.synonyms`:
/// what synonym filters read their `synonyms_set` rules with.
pub struct IndexSynonymSets<'a>(pub &'a Node);

impl SynonymSetsReader for IndexSynonymSets<'_> {
    fn rules(&self, sets: &[String], ignore_missing: bool) -> Result<Vec<String>, AnalysisError> {
        let node = self.0;
        // DelegatingIndexNotFoundActionListener: no index, no set
        let not_found = |reason: String| AnalysisError::Wrapped { kind: "resource_not_found_exception", reason, cause: None };
        let requested = format!("[{}]", sets.join(", "));
        if synonyms_index(node).is_none() {
            return Err(not_found(format!("synonyms sets {requested} not found")));
        }
        // checkExistingSetsThenFetchRules: one query for the sets that exist
        let response = search(
            node,
            json!({
                "query": {"bool": {"must": [{"terms": {SET_FIELD: sets}}], "filter": [{"term": {TYPE_FIELD: SET_TYPE}}]}},
                "size": sets.len(),
                "_source": [SET_FIELD]
            }),
        )
        .map_err(rules_failure)?;
        let existing: Vec<String> =
            hits(&response).iter().filter_map(|h| h["_source"][SET_FIELD].as_str().map(str::to_string)).collect();
        let missing: Vec<String> = sets.iter().filter(|s| !existing.contains(s)).cloned().collect();
        if !missing.is_empty() {
            if existing.is_empty() {
                return Err(not_found(format!("synonyms sets {requested} not found")));
            }
            if !ignore_missing {
                return Err(not_found(format!("synonyms sets {} not found", hash_set_string(&missing))));
            }
        }
        // fetchPagesWithPit: the rules by id, at most max_synonym_rules
        let max = node.indices_service().map_err(rules_failure)?.cluster_settings().max_synonym_rules().max(0) as usize;
        let mut rules = Vec::new();
        let mut after: Option<Value> = None;
        loop {
            let mut body = json!({
                "query": {"bool": {"must": [{"terms": {SET_FIELD: existing}}], "filter": [{"term": {TYPE_FIELD: RULE_TYPE}}]}},
                "size": PIT_BATCH_SIZE,
                "sort": [{ID_FIELD: {"order": "asc"}}, {"_doc": {"order": "asc"}}],
                "track_total_hits": true,
                "_source": [SYNONYMS_FIELD]
            });
            if let Some(a) = &after {
                body["search_after"] = a.clone();
            }
            let response = search(node, body).map_err(rules_failure)?;
            let page = hits(&response);
            let Some(last) = page.last() else { break };
            for hit in page {
                rules.push(hit["_source"][SYNONYMS_FIELD].as_str().unwrap_or_default().to_string());
                if rules.len() >= max {
                    return Ok(rules);
                }
            }
            after = Some(last["sort"].clone());
        }
        Ok(rules)
    }
}

/// The beforeIndexShardRecovery listener of this node: an index's shards
/// load the synonyms sets of its search analyzers before they recover. Run
/// now for the indices the node started with (their shards recovered
/// before this node could search `.synonyms`).
pub fn install(node: &Arc<Node>) {
    let Some(indices) = node.indices.clone() else { return };
    let weak = Arc::downgrade(node);
    let hook: ShardStartHook = Arc::new(move |svc: &IndexService| {
        let Some(node) = weak.upgrade() else { return Ok(()) };
        svc.reload_search_analyzers(None, false, &IndexSynonymSets(&node)).map(|_| ())
    });
    for (index, e) in indices.set_shard_start_hook(hook) {
        eprintln!("[{index}] its shards recovered without the synonyms sets of its search analyzers: {}", e.reason);
    }
}

/// A search on `.synonyms` sent with the synonyms origin: the response.
fn search(node: &Node, body: Value) -> Result<Value, EsException> {
    let req = RestRequest::internal("POST", &format!("/{ALIAS}/_search"), &[("index", ALIAS)], Some(body.to_string()), ORIGIN);
    let response = node.search_or_count(&req, true)?;
    serde_json::from_str(&response.body).map_err(|e| EsException::internal(format!("an unreadable synonyms search response: {e}")))
}

fn total_hits(response: &Value) -> i64 {
    response["hits"]["total"]["value"].as_i64().unwrap_or(0)
}

fn hits(response: &Value) -> &[Value] {
    response["hits"]["hits"].as_array().map(Vec::as_slice).unwrap_or(&[])
}

/// A realtime get on `.synonyms`: the document's source, None when it does
/// not exist; index_not_found_exception without the index.
fn get_source(node: &Node, id: &str) -> Result<Option<Value>, EsException> {
    let svc = synonyms_index(node).ok_or_else(|| EsException::index_not_found(ALIAS))?;
    let found = shard_get(&svc, id, None, true, false, MATCH_ANY, VersionType::Internal, false)?;
    Ok(found.map(|g| serde_json::from_slice(&g.source).unwrap_or(Value::Null)))
}

/// checkSynonymSetExists
fn check_set_exists(node: &Node, set: &str) -> Result<(), EsException> {
    match get_source(node, set).map_err(index_not_found_as_set(set))? {
        Some(_) => Ok(()),
        None => Err(set_not_found(set)),
    }
}

fn wait() -> ActiveShardWait {
    ActiveShardWait { count: None, timeout_ms: 60_000, timeout: "1m".to_string() }
}

fn index_item(id: String, source: String) -> WriteItem {
    let mut item = WriteItem::new(INDEX.to_string());
    item.id = Some(id);
    item.source = source.into_bytes();
    item
}

/// createSynonymSetIndexRequest
fn set_item(set: &str) -> WriteItem {
    index_item(set.to_string(), format!(r#"{{"{SET_FIELD}":{},"{TYPE_FIELD}":"{SET_TYPE}"}}"#, string(set)))
}

/// internalSynonymRuleId
fn rule_doc_id(set: &str, rule: &str) -> String {
    format!("{set}{RULE_ID_SEPARATOR}{rule}")
}

/// createSynonymRuleIndexRequest
fn rule_item(set: &str, rule: &Rule) -> WriteItem {
    index_item(
        rule_doc_id(set, &rule.id),
        format!(
            r#"{{"{SET_FIELD}":{},"{ID_FIELD}":{},"{SYNONYMS_FIELD}":{},"{TYPE_FIELD}":"{RULE_TYPE}"}}"#,
            string(set),
            string(&rule.id),
            string(&rule.synonyms)
        ),
    )
}

/// The outcomes of a bulk request, or "Error updating synonyms: " with
/// BulkResponse.buildFailureMessage when an item failed.
fn bulk(node: &Node, items: Vec<WriteItem>, refresh: RefreshPolicy) -> Result<Vec<ItemOutcome>, EsException> {
    let outcomes = execute_writes(node, items, refresh, &wait(), crate::write_pressure::CoordinatingCharge::Request)?;
    let mut message = String::from("failure in bulk execution:");
    let mut failed = false;
    for (i, o) in outcomes.iter().enumerate() {
        if let Err(e) = &o.result {
            failed = true;
            message.push_str(&format!(
                "\n[{i}]: index [{}], id [{}], message [{}]",
                o.index,
                o.id.as_deref().unwrap_or("null"),
                e.reason
            ));
        }
    }
    if failed {
        return Err(EsException::new("exception", format!("Error updating synonyms: {message}"), 500));
    }
    Ok(outcomes)
}

/// deleteSynonymsSetObjects: a delete-by-query of the set's objects on
/// `.synonyms` (missing indices ignored, conflicts proceed, a refresh at
/// the end): how many it deleted.
fn delete_set_objects(node: &Node, set: &str) -> Result<u64, EsException> {
    let Some(svc) = synonyms_index(node) else {
        return Ok(0);
    };
    let mut deleted = 0;
    let mut wrote = false;
    let mut after: Option<Value> = None;
    loop {
        let mut body = json!({
            "size": DELETE_BATCH_SIZE,
            "query": {"term": {SET_FIELD: {"value": set}}},
            "sort": ["_doc"],
            "_source": false
        });
        if let Some(a) = &after {
            body["search_after"] = json!([a]);
        }
        let response = search(node, body)?;
        let batch = hits(&response);
        if batch.is_empty() {
            break;
        }
        after = batch.last().and_then(|h| h["sort"].get(0)).cloned();
        let items = batch
            .iter()
            .filter_map(|h| h["_id"].as_str())
            .map(|id| {
                let mut item = WriteItem::new(INDEX.to_string());
                item.id = Some(id.to_string());
                item.delete = true;
                item
            })
            .collect::<Vec<_>>();
        let outcomes = execute_writes(node, items, RefreshPolicy::None, &wait(), crate::write_pressure::CoordinatingCharge::Request)?;
        wrote = true;
        let mut failures = Vec::new();
        for o in &outcomes {
            match &o.result {
                Ok((r, _)) if r.result == DocResult::Deleted => deleted += 1,
                Ok(_) => {}
                // version conflicts proceed
                Err(e) if e.error_type == "version_conflict_engine_exception" => {}
                Err(e) => failures.push(e.reason.clone()),
            }
        }
        if !failures.is_empty() {
            return Err(EsException::new("exception", format!("Error updating synonyms: {}", failures.join("\n")), 500));
        }
        if batch.len() < DELETE_BATCH_SIZE {
            break;
        }
    }
    if wrote {
        svc.refresh()?;
    }
    Ok(deleted)
}

/// checkSynonymRuleCount (every node here takes large sets)
fn check_rule_count(node: &Node, resulting: i64) -> Result<(), EsException> {
    let max = node.indices_service()?.cluster_settings().max_synonym_rules();
    if resulting > max {
        return Err(EsException::illegal_argument(format!("The number of synonym rules in a synonym set cannot exceed {max}")));
    }
    Ok(())
}

/// bulkUpdateSynonymsSet: the set document, then the rules, in chunks; only
/// the last chunk refreshes.
fn bulk_update_set(node: &Node, set: &str, rules: &[Rule]) -> Result<(), EsException> {
    ensure_index(node)?;
    let mut offset = 0;
    loop {
        let end = (offset + BULK_CHUNK_SIZE).min(rules.len());
        let last = end == rules.len();
        let mut items = Vec::new();
        if offset == 0 {
            items.push(set_item(set));
        }
        items.extend(rules[offset..end].iter().map(|r| rule_item(set, r)));
        bulk(node, items, if last { RefreshPolicy::Immediate } else { RefreshPolicy::None })?;
        if last {
            return Ok(());
        }
        offset = end;
    }
}

/// TransportReloadAnalyzersAction's outcome (ReloadAnalyzersResponse).
#[derive(Default)]
struct Reload {
    total: u32,
    successful: u32,
    /// the shard operations that failed: index, shard, failure
    failures: Vec<(String, u32, EsException)>,
    /// by index, the analyzers reloaded (those that would be on a preview)
    details: Vec<(String, Vec<String>)>,
}

/// TransportReloadAnalyzersAction over concrete indices: on each index, the
/// shard operation (MapperService.reloadSearchAnalyzers) of the first copy
/// on each node: this node's, and an unassigned replica as a copy on no
/// node, which counts as unavailable. An index's details are kept when it
/// reloaded an analyzer, or when the request names no resource.
fn reload(node: &Node, resource: Option<&str>, preview: bool, names: &[String]) -> Reload {
    let sets = IndexSynonymSets(node);
    let mut out = Reload::default();
    for name in names {
        let Some(Resolved::Managed(svc)) = node.resolve(name) else {
            continue;
        };
        out.total += 1;
        if svc.number_of_replicas() > 0 {
            out.total += 1;
        }
        match svc.reload_search_analyzers(resource, preview, &sets) {
            Ok(analyzers) => {
                out.successful += 1;
                if !analyzers.is_empty() || resource.is_none() {
                    out.details.push((name.clone(), analyzers));
                }
            }
            Err(e) => out.failures.push((name.clone(), 0, e)),
        }
    }
    out
}

impl Reload {
    /// ReloadAnalyzersResponse's XContent: the broadcast shards header
    /// (buildBroadcastShardsHeader), then the details by index in the order
    /// the HashMap of details iterates them, each with its analyzers and
    /// node ids as their HashSets iterate them.
    fn json(&self, node_id: &str) -> String {
        let failures = if self.failures.is_empty() {
            String::new()
        } else {
            let items: Vec<String> = self
                .failures
                .iter()
                .map(|(index, shard, e)| {
                    format!(
                        r#"{{"shard":{shard},"index":{},"status":"{}","reason":{{{}}}}}"#,
                        string(index),
                        crate::index_block::status_name(e.status),
                        crate::rest::exception_fields(e, false)
                    )
                })
                .collect();
            format!(r#","failures":[{}]"#, items.join(","))
        };
        let keys: Vec<&str> = self.details.iter().map(|(i, _)| i.as_str()).collect();
        let details: Vec<String> = core_codec_lucene::java_hash::hash_map_order(&keys)
            .into_iter()
            .map(|i| {
                let (index, analyzers) = &self.details[i];
                let names: Vec<&str> = analyzers.iter().map(String::as_str).collect();
                let names: Vec<String> =
                    core_codec_lucene::java_hash::hash_map_order(&names).into_iter().map(|j| string(names[j])).collect();
                format!(
                    r#"{{"index":{},"reloaded_analyzers":[{}],"reloaded_node_ids":[{}]}}"#,
                    string(index),
                    names.join(","),
                    string(node_id)
                )
            })
            .collect();
        format!(
            r#"{{"_shards":{{"total":{},"successful":{},"failed":{}{failures}}},"reload_details":[{}]}}"#,
            self.total,
            self.successful,
            self.failures.len(),
            details.join(",")
        )
    }
}

/// The open indices "*" expands to (ReloadAnalyzersRequest(set, preview,
/// "*") with its default options).
fn all_open_indices(node: &Node) -> Result<Vec<String>, EsException> {
    let project = Project::from_node(node)?;
    concrete_index_names(&project, IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED, true, &["*".to_string()])
}

/// The reload of the analyzers that use a set: ReloadAnalyzersResponse's
/// XContent.
fn reload_analyzers(node: &Node, set: &str) -> Result<String, EsException> {
    let names = all_open_indices(node)?;
    Ok(reload(node, Some(set), false, &names).json(node.indices_service()?.node_id()))
}

/// GET|POST /{index}/_reload_search_analyzers: RestReloadAnalyzersAction,
/// TransportReloadAnalyzersAction (BroadcastRequest's options: open
/// indices, closed ones forbidden).
pub fn reload_search_analyzers(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let resource = req.param("resource");
    let preview = req.param_as_bool("preview", false)?;
    let expressions = crate::indices_options::split_string_by_comma(&req.param("index").unwrap_or_default());
    let options = IndicesOptions::from_request(req, IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED)?;
    req.finish_prepare()?;
    let project = Project::from_node(node)?;
    let names = concrete_index_names(&project, options, true, &expressions)?;
    let outcome = reload(node, resource.as_deref(), preview, &names);
    Ok(Response::json(200, outcome.json(node.indices_service()?.node_id())))
}

/// Whether reopening indices loads the synonyms sets of their search
/// analyzers: the failure of the first that would not (its shards would
/// fail to start, which this node does not model).
pub fn check_shards_can_start(node: &Node, names: &[String]) -> Result<(), EsException> {
    for name in names {
        let Some(Resolved::Managed(svc)) = node.resolve(name) else { continue };
        if !svc.is_closed() {
            continue;
        }
        let analysis = es_index::settings::index_analyzers(&svc.metadata().settings, name)?;
        if let Some(e) = analysis.reload(None, false, &IndexSynonymSets(node)).failure {
            return Err(EsException::not_supported(format!(
                "an index whose shards fail to start is not supported yet: the search analyzers of [{name}] fail to load: {}",
                es_index::settings::analysis_exception(e).reason
            )));
        }
    }
    Ok(())
}

/// UpdateSynonymsResultStatus
#[derive(Clone, Copy, PartialEq)]
enum Status {
    Created,
    Updated,
    Deleted,
}

/// SynonymUpdateResponse (with RestToXContentListener's status): with the
/// reload of the analyzers that use the set, unless the request asked for
/// no refresh.
fn update_response(node: &Node, status: Status, set: &str, reload: bool) -> Result<Response, EsException> {
    let result = match status {
        Status::Created => "created",
        Status::Updated => "updated",
        Status::Deleted => "deleted",
    };
    let body = if reload {
        format!(r#"{{"result":"{result}","reload_analyzers_details":{}}}"#, reload_analyzers(node, set)?)
    } else {
        format!(r#"{{"result":"{result}"}}"#)
    };
    Ok(Response::json(if status == Status::Created { 201 } else { 200 }, body))
}

/// ActionRequestValidationException over the rules' validation errors.
fn validate_rules(rules: &[Rule]) -> Result<(), EsException> {
    let errors: Vec<String> = rules.iter().filter_map(Rule::validate).collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(EsException::validation(&errors))
    }
}

/// PUT /_synonyms/{id}: RestPutSynonymsAction, TransportPutSynonymsAction,
/// putSynonymsSet.
pub fn put_synonym(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let set = req.param("id").unwrap_or_default();
    let refresh = req.param_as_bool("refresh", true)?;
    let append = req.param_as_bool("append", false)?;
    let content = req.content().to_vec();
    let rules = parse_rules(&content, req.has_content())?;
    req.finish_prepare()?;
    if set.is_empty() {
        return Err(EsException::validation(&["synonyms set must be specified".to_string()]));
    }
    validate_rules(&rules)?;
    if append {
        return add_to_set(node, &set, &rules, refresh);
    }
    check_rule_count(node, rules.len() as i64)?;
    let created = delete_set_objects(node, &set)? == 0;
    bulk_update_set(node, &set, &rules)?;
    update_response(node, if created { Status::Created } else { Status::Updated }, &set, refresh)
}

/// addToSynonymsSet: a get (not a search, which may be stale) decides
/// created or updated; the existing rules count towards the limit.
fn add_to_set(node: &Node, set: &str, rules: &[Rule], refresh: bool) -> Result<Response, EsException> {
    let exists = match get_source(node, set) {
        Ok(found) => found.is_some(),
        Err(e) if e.error_type == "index_not_found_exception" => false,
        Err(e) => return Err(e),
    };
    let existing = if exists { count_rules(node, set, None)? } else { 0 };
    check_rule_count(node, existing + rules.len() as i64)?;
    bulk_update_set(node, set, rules)?;
    update_response(node, if exists { Status::Updated } else { Status::Created }, set, refresh)
}

/// The rules of a set (all but `except`), by a search counting its hits.
fn count_rules(node: &Node, set: &str, except: Option<&str>) -> Result<i64, EsException> {
    let mut query = json!({"bool": {
        "must": [{"term": {SET_FIELD: {"value": set}}}],
        "filter": [{"term": {TYPE_FIELD: {"value": RULE_TYPE}}}]
    }});
    if let Some(id) = except {
        query["bool"]["must_not"] = json!([{"term": {ID_FIELD: {"value": id}}}]);
    }
    let response = search(node, json!({"size": 0, "track_total_hits": true, "query": query}))?;
    Ok(total_hits(&response))
}

/// AbstractSynonymsPagedResultAction.Request.validate
fn validate_page(from: i64, size: i64) -> Result<(), EsException> {
    let mut errors = Vec::new();
    for (name, value) in [("from", from), ("size", size)] {
        if value < 0 {
            errors.push(format!("[{name}] must be a positive integer"));
        } else if value > MAX_SYNONYMS_RESULTS {
            errors.push(format!("[{name}] must be less than or equal to {MAX_SYNONYMS_RESULTS}"));
        }
    }
    if from + size > MAX_SYNONYMS_RESULTS {
        errors.push(format!(
            "Too many results to retrieve. [from] + [size] must be less than or equal to {MAX_SYNONYMS_RESULTS}"
        ));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(EsException::validation(&errors))
    }
}

/// The rules a search with `fields: [id, synonyms]` found (hitToSynonymRule).
fn hit_rules(response: &Value) -> Vec<Rule> {
    hits(response)
        .iter()
        .map(|h| {
            let field = |name: &str| h["fields"][name][0].as_str().unwrap_or_default().to_string();
            Rule { id: field(ID_FIELD), synonyms: field(SYNONYMS_FIELD) }
        })
        .collect()
}

fn rule_json(r: &Rule) -> String {
    format!(r#"{{"id":{},"synonyms":{}}}"#, string(&r.id), string(&r.synonyms))
}

/// GET /_synonyms/{id}: RestGetSynonymsAction, TransportGetSynonymsAction
/// (getSynonymSetRules from an offset, else getSynonymSetRulesPage).
pub fn get_synonym(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    if req.has_param("from") && req.has_param("search_after") {
        return Err(EsException::illegal_argument("[from] and [search_after] cannot be used together"));
    }
    let set = req.param("id").unwrap_or_default();
    let size = req.param_as_int("size")?.unwrap_or(10) as i64;
    let from = req.param_as_int("from")?.unwrap_or(0) as i64;
    let search_after = req.param("search_after").filter(|s| !s.trim_matches(|c: char| c.is_whitespace()).is_empty());
    req.finish_prepare()?;
    validate_page(from, size)?;
    let query = json!({"bool": {
        "must": [{"term": {SET_FIELD: {"value": set}}}],
        "filter": [{"term": {TYPE_FIELD: {"value": RULE_TYPE}}}]
    }});
    let mut body = json!({
        "size": size,
        "query": query,
        "sort": [{ID_FIELD: {"order": "asc"}}],
        "track_total_hits": true,
        "_source": false,
        "fields": [ID_FIELD, SYNONYMS_FIELD]
    });
    if from != 0 {
        body["from"] = json!(from);
    } else if let Some(after) = &search_after {
        body["search_after"] = json!([after]);
    }
    let response = search(node, body).map_err(index_not_found_as_set(&set))?;
    // handleSynonymRulesSearchResponse: no rule found, the set may still exist
    let total = total_hits(&response);
    if total == 0 {
        check_set_exists(node, &set)?;
    }
    let rules: Vec<String> = hit_rules(&response).iter().map(rule_json).collect();
    Ok(Response::json(200, format!(r#"{{"count":{total},"synonyms_set":[{}]}}"#, rules.join(","))))
}

/// The buckets of a terms aggregation on synonyms_set over `query`, by key.
fn set_buckets(node: &Node, query: Value) -> Result<Vec<(String, i64)>, EsException> {
    let response = search(
        node,
        json!({
            "size": 0,
            "query": query,
            "aggs": {"synonym_sets_aggr": {"terms": {"field": SET_FIELD, "order": {"_key": "asc"}, "size": MAX_SYNONYMS_SETS}}}
        }),
    )?;
    Ok(response["aggregations"]["synonym_sets_aggr"]["buckets"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .map(|b| (b["key"].as_str().unwrap_or_default().to_string(), b["doc_count"].as_i64().unwrap_or(0)))
        .collect())
}

/// GET /_synonyms: RestGetSynonymsSetsAction, getSynonymsSets (every set
/// with its rule count, empty sets included).
pub fn get_synonyms_sets(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let from = req.param_as_int("from")?.unwrap_or(0) as i64;
    let size = req.param_as_int("size")?.unwrap_or(10) as i64;
    req.finish_prepare()?;
    validate_page(from, size)?;
    let term = |value: &str| json!({"term": {TYPE_FIELD: {"value": value}}});
    // the service adds minimum_should_match 1, which a bool query of should
    // clauses alone already applies
    let all = json!({"bool": {"should": [term(SET_TYPE), term(RULE_TYPE)]}});
    let sets = match set_buckets(node, all) {
        Ok(sets) => sets,
        // the system index is not created yet: no set stored
        Err(e) if e.error_type == "index_not_found_exception" => Vec::new(),
        Err(e) => return Err(e),
    };
    let rule_counts: BTreeMap<String, i64> =
        if sets.is_empty() { BTreeMap::new() } else { set_buckets(node, term(RULE_TYPE))?.into_iter().collect() };
    let results: Vec<String> = sets
        .iter()
        .skip(from as usize)
        .take(size as usize)
        .map(|(name, _)| {
            format!(r#"{{"synonyms_set":{},"count":{}}}"#, string(name), rule_counts.get(name).copied().unwrap_or(0))
        })
        .collect();
    Ok(Response::json(200, format!(r#"{{"count":{},"results":[{}]}}"#, sets.len(), results.join(","))))
}

/// DELETE /_synonyms/{id}: deleteSynonymsSet, refused while an index's
/// analyzers use the set (a preview of their reload names them).
pub fn delete_synonym(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let set = req.param("id").unwrap_or_default();
    req.finish_prepare()?;
    if set.is_empty() {
        return Err(EsException::validation(&["synonyms set must be specified".to_string()]));
    }
    let names = all_open_indices(node)?;
    let preview = reload(node, Some(&set), true, &names);
    if !preview.details.is_empty() {
        let indices: Vec<String> = preview.details.iter().map(|(i, _)| i.clone()).collect();
        let listed = hash_set_string(&indices);
        return Err(EsException::illegal_argument(format!(
            "synonyms set [{set}] cannot be deleted as it is used in the following indices: {}",
            &listed[1..listed.len() - 1]
        )));
    }
    if delete_set_objects(node, &set)? == 0 {
        return Err(set_not_found(&set));
    }
    Ok(Response::json(200, r#"{"acknowledged":true}"#.to_string()))
}

/// PUT /_synonyms/{set_id}/{rule_id}: putSynonymRule.
pub fn put_synonym_rule(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let set = req.param("set_id").unwrap_or_default();
    let rule_id = req.param("rule_id").unwrap_or_default();
    let refresh = req.param_as_bool("refresh", true)?;
    let content = req.content().to_vec();
    let rule = parse_rule_body(&content, req.has_content(), &rule_id)?;
    req.finish_prepare()?;
    let mut errors = Vec::new();
    if set.is_empty() {
        errors.push("synonyms set must be specified".to_string());
    }
    if rule.id.is_empty() {
        errors.push("synonym rule id must be specified".to_string());
    }
    errors.extend(rule.validate());
    if !errors.is_empty() {
        return Err(EsException::validation(&errors));
    }
    check_set_exists(node, &set)?;
    // the rule itself does not count, so a rule at the limit can change
    let size = count_rules(node, &set, Some(&rule.id))?;
    check_rule_count(node, size + 1)?;
    let outcomes = bulk(node, vec![rule_item(&set, &rule)], RefreshPolicy::Immediate)?;
    let created = matches!(&outcomes[0].result, Ok((r, _)) if r.result == DocResult::Created);
    update_response(node, if created { Status::Created } else { Status::Updated }, &set, refresh)
}

/// GET /_synonyms/{set_id}/{rule_id}: getSynonymRule.
pub fn get_synonym_rule(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let set = req.param("set_id").unwrap_or_default();
    let rule_id = req.param("rule_id").unwrap_or_default();
    req.finish_prepare()?;
    check_set_exists(node, &set)?;
    let Some(source) = get_source(node, &rule_doc_id(&set, &rule_id))? else {
        return Err(resource_not_found(format!("synonym rule [{rule_id}] not found")));
    };
    let field = |name: &str| source[name].as_str().unwrap_or_default().to_string();
    Ok(Response::json(200, rule_json(&Rule { id: field(ID_FIELD), synonyms: field(SYNONYMS_FIELD) })))
}

/// DELETE /_synonyms/{set_id}/{rule_id}: deleteSynonymRule.
pub fn delete_synonym_rule(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let set = req.param("set_id").unwrap_or_default();
    let rule_id = req.param("rule_id").unwrap_or_default();
    let refresh = req.param_as_bool("refresh", true)?;
    req.finish_prepare()?;
    if synonyms_index(node).is_none() {
        return Err(set_not_found(&set));
    }
    let mut item = WriteItem::new(INDEX.to_string());
    item.id = Some(rule_doc_id(&set, &rule_id));
    item.delete = true;
    let outcomes = execute_writes(node, vec![item], RefreshPolicy::Immediate, &wait(), crate::write_pressure::CoordinatingCharge::Request)?;
    let result = outcomes.into_iter().next().map(|o| o.result).expect("one item");
    match result.map_err(index_not_found_as_set(&set))? {
        (r, _) if r.result == DocResult::NotFound => {
            check_set_exists(node, &set)?;
            Err(resource_not_found(format!("synonym rule [{rule_id}] not found on synonyms set [{set}]")))
        }
        _ => update_response(node, Status::Deleted, &set, refresh),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(s: &str) -> Rule {
        Rule { id: "r".into(), synonyms: s.into() }
    }

    #[test]
    fn rules_validate_like_solr_synonym_parser() {
        assert_eq!(rule("").validate().as_deref(), Some("[synonyms] field can't be empty"));
        assert_eq!(
            rule("bye => => goodbye").validate().as_deref(),
            Some("More than one explicit mapping specified in the same synonyms rule: [bye => => goodbye]")
        );
        assert_eq!(rule(" => goodbye").validate().as_deref(), Some("Incorrect syntax for [synonyms]: [ => goodbye]"));
        assert_eq!(rule("bye => ").validate().as_deref(), Some("Incorrect syntax for [synonyms]: [bye => ]"));
        assert_eq!(rule("bye, goodbye,  ").validate().as_deref(), Some("Incorrect syntax for [synonyms]: [bye, goodbye,  ]"));
        assert_eq!(rule("hello, hi").validate(), None);
        assert_eq!(rule("bye => goodbye").validate(), None);
        // a backslash escapes the separator
        assert_eq!(split(r"a\,b,c", ","), vec![r"a\,b".to_string(), "c".to_string()]);
        assert_eq!(rule(r"a\=>b").validate(), None);
    }

    fn causes(e: &EsException) -> Vec<String> {
        let mut out = Vec::new();
        let mut next = e.caused_by.as_deref();
        while let Some(c) = next {
            out.push(format!("{}: {}", c.error_type, c.reason));
            next = c.caused_by.as_deref();
        }
        out
    }

    #[test]
    fn put_bodies_parse_like_the_object_parsers() {
        let rules = parse_rules(br#"{"synonyms_set":[{"synonyms":"a, b"},{"id":"x","synonyms":"c => d"}]}"#, true).unwrap();
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[1].id, "x");
        assert!(!rules[0].id.is_empty());
        let e = parse_rules(br#"{"foo":[]}"#, true).unwrap_err();
        assert_eq!(e.reason, r#"Failed to parse: {"foo":[]}"#);
        assert_eq!(causes(&e), ["x_content_parse_exception: [1:2] [synonyms_set] unknown field [foo]"]);
        let e = parse_rules(br#"{}"#, true).unwrap_err();
        assert_eq!(causes(&e), ["illegal_argument_exception: Required [synonyms_set]"]);
        let e = parse_rules(b"", false).unwrap_err();
        assert!(e.caused_by.as_ref().is_some_and(|c| c.error_type == "null_pointer_exception" && c.null_reason));
        // the wrapper points where the parser stands: a missing field is
        // found at the end of the rule
        let e = parse_rules(br#"{"synonyms_set":[{"id":"r1"}]}"#, true).unwrap_err();
        assert_eq!(
            causes(&e),
            [
                "x_content_parse_exception: [1:28] [synonyms_set] failed to parse field [synonyms_set]",
                "illegal_argument_exception: Required [synonyms]"
            ]
        );
        // an unknown field: at its name, the wrapper at its value
        let e = parse_rules(br#"{"synonyms_set":[{"synonyms":"a, b","bogus":1}]}"#, true).unwrap_err();
        assert_eq!(
            causes(&e),
            [
                "x_content_parse_exception: [1:45] [synonyms_set] failed to parse field [synonyms_set]",
                "x_content_parse_exception: [1:37] [synonym_rule] unknown field [bogus]"
            ]
        );
    }

    #[test]
    fn a_value_in_the_rule_array_makes_the_rule_parser_read_on() {
        // the next token starts an object: that object is the rule
        let rules = parse_rules(br#"{"synonyms_set":["x",{"id":"y","synonyms":"a, b"}]}"#, true).unwrap();
        assert_eq!(rules, vec![Rule { id: "y".into(), synonyms: "a, b".into() }]);
        // the end of the array
        let e = parse_rules(br#"{"synonyms_set":["a, b"]}"#, true).unwrap_err();
        assert_eq!(
            causes(&e),
            [
                "x_content_parse_exception: [1:24] [synonyms_set] failed to parse field [synonyms_set]",
                "x_content_parse_exception: [1:24] [synonym_rule] Expected START_OBJECT but was: END_ARRAY"
            ]
        );
        // another value
        let e = parse_rules(br#"{"synonyms_set":[1,2]}"#, true).unwrap_err();
        assert_eq!(causes(&e)[1], "x_content_parse_exception: [1:20] [synonym_rule] Expected START_OBJECT but was: VALUE_NUMBER");
        // a nested array
        let e = parse_rules(br#"{"synonyms_set":[[]]}"#, true).unwrap_err();
        assert_eq!(causes(&e)[1], "illegal_state_exception: expected value but got [START_ARRAY]");
        // a rule body that is no object
        let e = parse_rule_body(b"[]", true, "r").unwrap_err();
        assert_eq!(causes(&e), ["x_content_parse_exception: [1:1] [synonyms] Expected START_OBJECT but was: START_ARRAY"]);
    }
}
