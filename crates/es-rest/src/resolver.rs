// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   cluster/metadata/IndexNameExpressionResolver.java (concreteIndices,
//     resolveExpressionsToResources, validateResourceExpression,
//     checkForRemoteIndexExpression, notFoundException, shouldTrackConcreteIndex,
//     addIndex, ensureAliasOrIndexExists, resolveIndicesForDataStreamRelatedAbstraction,
//     WildcardExpressionResolver, DateMathExpressionResolver (scanner),
//     SelectorResolver, combineSelector, isNoneExpression)
//   transport/RemoteClusterAware.java (isRemoteIndexName, getRemoteIndexExpressions)
//   action/support/IndexComponentSelector.java
//   cluster/metadata/ProjectMetadata.java (getConcrete*Indices, findDataStreams)
//   cluster/metadata/IndexAbstraction.java (isDataStreamRelated)
//
// Index expressions to concrete index names, against the project view this
// node holds: the indices it serves (writable and read-only) and the data
// streams of an adopted cluster state.
//
// Where Elasticsearch collects wildcard matches into a HashSet of records
// whose hash includes an enum's identity hash, the order differs from one
// JVM to the next; this port takes those matches in name order.
//
// Not supported yet, each an explicit error: aliases (no index this node
// can open has one; an adopted read-only index may), system indices (their
// access rules), and date math placeholders in `<...>` names.

use std::collections::{BTreeMap, BTreeSet};

use es_codec::index_metadata::{IndexState, SettingValue};
use es_index::errors::EsException;
use es_index::gateway::DataStreamInfo;
use serde_json::Value;

use crate::action::Node;
use crate::glob::{glob_match, is_match_all_pattern, is_simple_match_pattern, is_suffix_match_pattern};
use crate::indices_options::IndicesOptions;
use crate::settings_xcontent::Settings;

/// The index metadata the index APIs read.
#[derive(Clone, Debug)]
pub struct IndexMeta {
    pub name: String,
    pub uuid: String,
    pub open: bool,
    pub hidden: bool,
    pub system: bool,
    /// index.frozen (what ignore_throttled filters)
    pub frozen: bool,
    pub settings: Settings,
    /// the stored mapping source, `{"_doc": {...}}`
    pub mapping: Option<Value>,
    /// alias names on the index
    pub aliases: Vec<String>,
    /// the data stream the index belongs to
    pub data_stream: Option<String>,
}

/// ProjectMetadata as far as index expressions need it.
#[derive(Clone, Debug, Default)]
pub struct Project {
    pub indices: BTreeMap<String, IndexMeta>,
    pub data_streams: BTreeMap<String, DataStreamInfo>,
    /// index alias and data stream alias names
    pub aliases: BTreeSet<String>,
}

fn setting_is_true(settings: &Settings, key: &str) -> bool {
    matches!(settings.get(key), Some(SettingValue::Str(v)) if v == "true")
}

impl Project {
    /// The project of a node started on a data path.
    pub fn from_node(node: &Node) -> Result<Project, EsException> {
        let indices = node
            .indices
            .as_ref()
            .ok_or_else(|| EsException::not_supported("index metadata needs a node started with --data"))?;
        let mut project = Project::default();
        for svc in indices.all() {
            let md = svc.metadata();
            let mapping = match &md.mapping {
                Some(bytes) => Some(serde_json::from_slice(bytes).map_err(|e| EsException::internal(e.to_string()))?),
                None => None,
            };
            project.indices.insert(
                md.name.clone(),
                IndexMeta {
                    name: md.name.clone(),
                    uuid: md.uuid().to_string(),
                    open: md.state == IndexState::Open,
                    hidden: setting_is_true(&md.settings, "index.hidden"),
                    system: md.system,
                    frozen: setting_is_true(&md.settings, "index.frozen"),
                    settings: md.settings.clone(),
                    mapping,
                    aliases: Vec::new(),
                    data_stream: None,
                },
            );
        }
        for (name, f) in indices.foreign() {
            let mut settings = Settings::new();
            if let Some(obj) = f.metadata.get("settings").and_then(Value::as_object) {
                for (k, v) in obj {
                    let value = match v {
                        Value::String(s) => SettingValue::Str(s.clone()),
                        Value::Array(items) => SettingValue::List(
                            items.iter().map(|i| i.as_str().map(str::to_string).unwrap_or_else(|| i.to_string())).collect(),
                        ),
                        other => SettingValue::Str(other.to_string()),
                    };
                    settings.insert(k.clone(), value);
                }
            }
            let aliases = f.metadata.get("aliases").and_then(Value::as_object).map(|a| a.keys().cloned().collect()).unwrap_or_default();
            project.indices.insert(
                name.clone(),
                IndexMeta {
                    name: name.clone(),
                    uuid: f.uuid.clone(),
                    open: f.metadata.get("state").and_then(Value::as_str) != Some("close"),
                    hidden: setting_is_true(&settings, "index.hidden"),
                    system: f.metadata.get("system").and_then(Value::as_bool).unwrap_or(false),
                    frozen: setting_is_true(&settings, "index.frozen"),
                    settings,
                    mapping: f.mapping.clone(),
                    aliases,
                    data_stream: None,
                },
            );
        }
        let streams = indices.data_streams()?;
        for ds in streams.streams {
            for i in ds.indices.iter().chain(&ds.failure_indices) {
                if let Some(meta) = project.indices.get_mut(i) {
                    meta.data_stream = Some(ds.name.clone());
                }
            }
            project.data_streams.insert(ds.name.clone(), ds);
        }
        project.aliases.extend(streams.aliases);
        for meta in project.indices.values() {
            project.aliases.extend(meta.aliases.iter().cloned());
        }
        Ok(project)
    }

    /// IndexNameExpressionResolver.hasIndexAbstraction (without date math):
    /// an index, data stream or alias of that name exists
    pub fn has_abstraction(&self, name: &str) -> bool {
        self.lookup(name).is_some()
    }

    fn lookup(&self, name: &str) -> Option<Abstraction<'_>> {
        if let Some(i) = self.indices.get(name) {
            return Some(Abstraction::Index(i));
        }
        if let Some(ds) = self.data_streams.get(name) {
            return Some(Abstraction::DataStream(ds));
        }
        self.aliases.get(name).map(|a| Abstraction::Alias(a))
    }

    /// getIndicesLookup().values(), in name order
    fn abstractions(&self) -> Vec<Abstraction<'_>> {
        let mut names: BTreeSet<&str> = self.indices.keys().map(String::as_str).collect();
        names.extend(self.data_streams.keys().map(String::as_str));
        names.extend(self.aliases.iter().map(String::as_str));
        names.into_iter().filter_map(|n| self.lookup(n)).collect()
    }
}

/// IndexAbstraction
#[derive(Clone, Copy)]
enum Abstraction<'p> {
    Index(&'p IndexMeta),
    DataStream(&'p DataStreamInfo),
    Alias(&'p str),
}

impl Abstraction<'_> {
    fn name(&self) -> &str {
        match self {
            Abstraction::Index(i) => &i.name,
            Abstraction::DataStream(d) => &d.name,
            Abstraction::Alias(a) => a,
        }
    }

    fn is_hidden(&self) -> bool {
        match self {
            Abstraction::Index(i) => i.hidden,
            Abstraction::DataStream(d) => d.hidden,
            Abstraction::Alias(_) => false,
        }
    }

    fn is_system(&self) -> bool {
        match self {
            Abstraction::Index(i) => i.system,
            Abstraction::DataStream(d) => d.system,
            Abstraction::Alias(_) => false,
        }
    }

    /// IndexAbstraction.isDataStreamRelated: a data stream (and a data
    /// stream alias); a concrete index never is, backing indices included
    fn is_data_stream_related(&self) -> bool {
        matches!(self, Abstraction::DataStream(_))
    }
}

fn aliases_not_supported(name: &str) -> EsException {
    EsException::not_supported(format!("[{name}] is an alias; aliases are not supported yet"))
}

fn system_not_supported(name: &str) -> EsException {
    EsException::not_supported(format!("[{name}] is a system index or data stream; system indices are not supported yet"))
}

/// IndexComponentSelector
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Selector {
    Data,
    Failures,
}

impl Selector {
    fn by_key(key: &str) -> Option<Selector> {
        match key {
            "data" => Some(Selector::Data),
            "failures" => Some(Selector::Failures),
            _ => None,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Selector::Data => "data",
            Selector::Failures => "failures",
        }
    }
}

const SELECTOR_SEPARATOR: &str = "::";

/// combineSelector: the data selector is implied.
fn combine_selector(base: &str, selector: Option<Selector>) -> String {
    match selector {
        None | Some(Selector::Data) => base.to_string(),
        Some(s) => format!("{base}{SELECTOR_SEPARATOR}{}", s.key()),
    }
}

/// SelectorResolver.splitSelectorExpression + resolveAndValidateSelectorString.
fn split_selector(expression: &str) -> Result<(String, Option<Selector>), EsException> {
    let Some(pos) = expression.rfind(SELECTOR_SEPARATOR) else {
        return Ok((expression.to_string(), None));
    };
    let suffix = &expression[pos + SELECTOR_SEPARATOR.len()..];
    let selector = Selector::by_key(suffix).ok_or_else(|| {
        EsException::invalid_index_name(expression, &format!("invalid usage of :: separator, [{suffix}] is not a recognized selector"))
    })?;
    let base = &expression[..pos];
    if base.contains(SELECTOR_SEPARATOR) {
        return Err(EsException::invalid_index_name(
            expression,
            "Invalid usage of :: separator, only one :: separator is allowed per expression",
        ));
    }
    Ok((base.to_string(), Some(selector)))
}

/// UnsupportedSelectorException
fn unsupported_selector(expression: &str) -> EsException {
    EsException::new("unsupported_selector_exception", format!("Index component selectors are not supported in this context but found selector in expression [{expression}]"), 400)
}

/// A resolved resource: (name, selector), ResolvedExpression's equality.
type Resolved = (String, Option<Selector>);

struct Context<'p> {
    project: &'p Project,
    options: IndicesOptions,
    include_data_streams: bool,
}

impl Context<'_> {
    /// ResolvedExpression(name, options): the data selector when selectors
    /// are allowed
    fn default_selector(&self) -> Option<Selector> {
        self.options.allow_selectors.then_some(Selector::Data)
    }

    /// SelectorResolver.parseExpression
    fn parse_expression(&self, expression: &str) -> Result<Resolved, EsException> {
        let (base, selector) = split_selector(expression)?;
        if self.options.allow_selectors {
            Ok((base, Some(selector.unwrap_or(Selector::Data))))
        } else {
            if selector.is_some() {
                return Err(unsupported_selector(expression));
            }
            Ok((base, None))
        }
    }

    /// SelectorResolver.selectorsValidatedAndMatchesPredicate
    fn matches_after_selector(&self, expression: &str, predicate: impl Fn(&str) -> bool) -> Result<bool, EsException> {
        let (base, selector) = split_selector(expression)?;
        if !self.options.allow_selectors && selector.is_some() {
            return Err(unsupported_selector(expression));
        }
        Ok(predicate(&base))
    }

    /// SelectorResolver.parseMatchAllToSelector
    fn match_all_selector(&self, expression: &str) -> Result<Option<Selector>, EsException> {
        let (_, selector) = split_selector(expression)?;
        if self.options.allow_selectors {
            Ok(Some(selector.unwrap_or(Selector::Data)))
        } else {
            if selector.is_some() {
                return Err(unsupported_selector(expression));
            }
            Ok(None)
        }
    }

    fn include_regular(&self, selector: Option<Selector>) -> bool {
        !self.options.allow_selectors || selector.is_none_or(|s| s == Selector::Data)
    }

    fn include_failures(&self, selector: Option<Selector>) -> bool {
        if self.options.allow_selectors {
            selector == Some(Selector::Failures)
        } else {
            self.options.include_failure_indices
        }
    }
}

/// notFoundException(String... indexExpressions)
fn not_found(expressions: &[String]) -> EsException {
    match expressions {
        [] => EsException::index_not_found_because("_all", "no indices exist"),
        [one] if one == "_all" => EsException::index_not_found_because("_all", "no indices exist"),
        [one] => EsException::index_not_found(one),
        many => EsException::index_expressions_not_found(many),
    }
}

/// IndexNameExpressionResolver.concreteIndexNames for a request: the
/// concrete index names in resolution order, without duplicates.
pub fn concrete_index_names(
    project: &Project,
    options: IndicesOptions,
    include_data_streams: bool,
    expressions: &[String],
) -> Result<Vec<String>, EsException> {
    let ctx = Context { project, options, include_data_streams };
    let resources = resolve_expressions_to_resources(&ctx, expressions)?;
    let mut result: Vec<String> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut add = |name: &str, result: &mut Vec<String>| {
        if seen.insert(name.to_string()) {
            result.push(name.to_string());
        }
    };
    for (resource, selector) in &resources {
        let abstraction = project.lookup(resource).expect("resolved resources exist");
        match abstraction {
            Abstraction::Alias(name) => return Err(aliases_not_supported(name)),
            Abstraction::DataStream(ds) => {
                // resolveIndicesForDataStreamRelatedAbstraction
                if ctx.include_regular(*selector) {
                    for i in &ds.indices {
                        if should_track_concrete_index(&ctx, i)? {
                            add(i, &mut result);
                        }
                    }
                }
                if ctx.include_failures(*selector) {
                    for i in &ds.failure_indices {
                        if should_track_concrete_index(&ctx, i)? {
                            add(i, &mut result);
                        }
                    }
                }
            }
            Abstraction::Index(meta) => {
                // a backing index resolves to itself; it has no failure
                // indices of its own
                if (!meta.data_stream.is_some() || ctx.include_regular(*selector)) && should_track_concrete_index(&ctx, &meta.name)? {
                    add(&meta.name, &mut result);
                }
            }
        }
    }
    if !options.allow_no_indices && result.is_empty() {
        return Err(not_found(expressions));
    }
    // SystemResourceAccess.checkSystemIndexAccess
    if let Some(system) = result.iter().find(|n| project.indices.get(*n).is_some_and(|m| m.system)) {
        return Err(system_not_supported(system));
    }
    Ok(result)
}

/// shouldTrackConcreteIndex + addIndex
fn should_track_concrete_index(ctx: &Context, name: &str) -> Result<bool, EsException> {
    let meta = ctx.project.indices.get(name).ok_or_else(|| {
        EsException::internal(format!("data stream member [{name}] is not an index of the cluster state"))
    })?;
    if !meta.open {
        if ctx.options.forbid_closed_indices() && !ctx.options.ignore_unavailable {
            return Err(EsException::new("index_closed_exception", "closed", 400).with_index(&meta.name, &meta.uuid));
        }
        return Ok(!ctx.options.forbid_closed_indices() && add_index(ctx, meta));
    }
    Ok(add_index(ctx, meta))
}

/// addIndex: ignore_throttled skips frozen indices
fn add_index(ctx: &Context, meta: &IndexMeta) -> bool {
    !ctx.options.ignore_throttled || !meta.frozen
}

/// resolveExpressionsToResources
fn resolve_expressions_to_resources(ctx: &Context, expressions: &[String]) -> Result<Vec<Resolved>, EsException> {
    let expand = ctx.options.expand_wildcard_expressions();
    if !expand {
        if expressions.is_empty() || (expressions.len() == 1 && ctx.matches_after_selector(&expressions[0], |s| s == "_all")?) {
            return Ok(Vec::new());
        }
    } else if expressions.is_empty()
        || (expressions.len() == 1 && ctx.matches_after_selector(&expressions[0], |s| s == "_all" || is_match_all_pattern(s))?)
    {
        let selector = match expressions {
            [one] => ctx.match_all_selector(one)?,
            _ => ctx.default_selector(),
        };
        return resolve_all(ctx, selector);
    } else if expressions.len() == 2 && expressions[0] == "*" && expressions[1] == "-*" {
        // isNoneExpression
        return Ok(Vec::new());
    }

    // a LinkedHashSet once wildcards are involved, else an ArrayList
    let as_set = expand && expressions.iter().any(|e| is_simple_match_pattern(e));
    let mut resources: Vec<Resolved> = Vec::new();
    for original in expressions {
        let is_exclusion = original.starts_with('-');
        let base = if is_exclusion { &original[1..] } else { original.as_str() };
        let (base, selector) = ctx.parse_expression(base)?;
        let base = resolve_date_math(&base)?;
        validate_resource_expression(is_exclusion, &base, expressions)?;
        if expand && is_simple_match_pattern(&base) {
            let matching = match_wildcard_to_resources(ctx, &base, selector)?;
            if !ctx.options.allow_no_indices && matching.is_empty() {
                return Err(not_found(&[combine_selector(&base, selector)]));
            }
            if is_exclusion {
                resources.retain(|r| !matching.contains(r));
            } else {
                for m in matching {
                    if !resources.contains(&m) {
                        resources.push(m);
                    }
                }
            }
        } else if is_exclusion {
            let target = (base.clone(), selector);
            if as_set {
                resources.retain(|r| *r != target);
            } else if let Some(pos) = resources.iter().position(|r| *r == target) {
                resources.remove(pos);
            }
        } else if ensure_alias_or_index_exists(ctx, &base, selector)? {
            let r = (base.clone(), selector);
            if !as_set || !resources.contains(&r) {
                resources.push(r);
            }
        }
    }
    Ok(resources)
}

/// validateResourceExpression + checkForRemoteIndexExpression
fn validate_resource_expression(is_exclusion: bool, current: &str, expressions: &[String]) -> Result<(), EsException> {
    if current.is_empty() {
        return Err(EsException::invalid_index_name(
            "",
            if is_exclusion { "exclusion cannot be empty" } else { "expression cannot be empty" },
        ));
    }
    if current.starts_with('_') {
        return Err(EsException::invalid_index_name(current, "must not start with '_'."));
    }
    if is_remote_index_name(current) {
        let remote: Vec<&str> = expressions.iter().map(String::as_str).filter(|e| is_remote_index_name(e)).collect();
        return Err(EsException::illegal_argument(format!(
            "Cross-cluster calls are not supported in this context but remote indices were requested: [{}]",
            remote.join(", ")
        )));
    }
    Ok(())
}

/// RemoteClusterAware.isRemoteIndexName
fn is_remote_index_name(expression: &str) -> bool {
    if expression.is_empty() || expression.starts_with('<') || expression.starts_with("-<") {
        return false;
    }
    match expression.find(':') {
        Some(idx) => idx > 0 && !expression[idx..].starts_with(SELECTOR_SEPARATOR),
        None => false,
    }
}

/// ensureAliasOrIndexExists
fn ensure_alias_or_index_exists(ctx: &Context, name: &str, selector: Option<Selector>) -> Result<bool, EsException> {
    let ignore_unavailable = ctx.options.ignore_unavailable;
    let Some(abstraction) = ctx.project.lookup(name) else {
        return if ignore_unavailable { Ok(false) } else { Err(not_found(&[name.to_string()])) };
    };
    if let Abstraction::Alias(a) = abstraction {
        // ignoreAliases (delete index): an alias counts as unavailable
        if ctx.options.ignore_aliases {
            if ignore_unavailable {
                return Ok(false);
            }
            return Err(EsException::illegal_argument(format!(
                "The provided expression [{name}] matches an alias, specify the corresponding concrete indices instead."
            )));
        }
        return Err(aliases_not_supported(a));
    }
    if abstraction.is_data_stream_related() && !ctx.include_data_streams {
        if ignore_unavailable {
            return Ok(false);
        }
        return Err(not_found(&[name.to_string()]).with_meta("excluded_ds", "true"));
    }
    if ctx.options.allow_selectors && selector == Some(Selector::Failures) && !abstraction.is_data_stream_related() {
        if ignore_unavailable {
            return Ok(false);
        }
        return Err(not_found(&[combine_selector(name, selector)]));
    }
    Ok(true)
}

/// WildcardExpressionResolver.resolveAll
fn resolve_all(ctx: &Context, selector: Option<Selector>) -> Result<Vec<Resolved>, EsException> {
    let mut resolved: Vec<Resolved> = Vec::new();
    // resolveEmptyOrTrivialWildcard: the concrete indices by state and
    // visibility (getConcrete*Indices)
    let o = ctx.options;
    let data = selector.is_none_or(|s| s == Selector::Data);
    if data && (o.match_open || o.match_closed) {
        for meta in ctx.project.indices.values() {
            let state_ok = if meta.open { o.match_open } else { o.match_closed };
            if state_ok && (o.include_hidden || !meta.hidden) {
                if meta.system && meta.name.starts_with('.') {
                    return Err(system_not_supported(&meta.name));
                }
                resolved.push((meta.name.clone(), ctx.default_selector()));
            }
        }
    }
    if !ctx.include_data_streams && o.ignore_aliases {
        return Ok(resolved);
    }
    // data streams and aliases
    for a in ctx.project.abstractions() {
        if !(o.include_hidden || !a.is_hidden()) {
            continue;
        }
        let candidate = match a {
            Abstraction::DataStream(_) => ctx.include_data_streams,
            Abstraction::Alias(_) if o.ignore_aliases => false,
            Abstraction::Alias(name) => return Err(aliases_not_supported(name)),
            Abstraction::Index(_) => false,
        };
        if !candidate {
            continue;
        }
        if a.is_system() {
            return Err(system_not_supported(a.name()));
        }
        for r in expand_to_open_closed(ctx, a, selector)? {
            if !resolved.contains(&r) {
                resolved.push(r);
            }
        }
    }
    Ok(resolved)
}

/// WildcardExpressionResolver.matchWildcardToResources: matches in name
/// order (see the header on Elasticsearch's own order).
fn match_wildcard_to_resources(ctx: &Context, pattern: &str, selector: Option<Selector>) -> Result<Vec<Resolved>, EsException> {
    let mut matched: Vec<Resolved> = Vec::new();
    let suffix = is_suffix_match_pattern(pattern);
    let all = is_match_all_pattern(pattern);
    for a in ctx.project.abstractions() {
        let name_matches = if suffix {
            a.name().starts_with(&pattern[..pattern.len() - 1])
        } else {
            all || glob_match(pattern, a.name())
        };
        if !name_matches || !should_expand_to_index_abstraction(ctx, pattern, a)? {
            continue;
        }
        for r in expand_to_open_closed(ctx, a, selector)? {
            if !matched.contains(&r) {
                matched.push(r);
            }
        }
    }
    matched.sort();
    Ok(matched)
}

/// shouldExpandToIndexAbstraction
fn should_expand_to_index_abstraction(ctx: &Context, pattern: &str, a: Abstraction) -> Result<bool, EsException> {
    if ctx.options.ignore_aliases && matches!(a, Abstraction::Alias(_)) {
        return Ok(false);
    }
    if !ctx.include_data_streams && a.is_data_stream_related() {
        return Ok(false);
    }
    if !ctx.options.include_hidden {
        // hidden names starting with "." match a pattern starting with "."
        if a.is_hidden() && !(pattern.starts_with('.') && a.name().starts_with('.')) {
            return Ok(false);
        }
    }
    if let Abstraction::Alias(name) = a {
        return Err(aliases_not_supported(name));
    }
    if a.is_system() {
        return Err(system_not_supported(a.name()));
    }
    Ok(true)
}

/// expandToOpenClosed
fn expand_to_open_closed(ctx: &Context, a: Abstraction, selector: Option<Selector>) -> Result<Vec<Resolved>, EsException> {
    let o = ctx.options;
    // excludeState
    let excluded = |meta: &IndexMeta| match (o.match_open, o.match_closed) {
        (true, true) => false,
        (true, false) => !meta.open,
        (false, true) => meta.open,
        (false, false) => false,
    };
    let mut out = Vec::new();
    let push = |name: &str, out: &mut Vec<Resolved>| -> Result<(), EsException> {
        let meta = ctx.project.indices.get(name).ok_or_else(|| {
            EsException::internal(format!("data stream member [{name}] is not an index of the cluster state"))
        })?;
        if !excluded(meta) {
            out.push((name.to_string(), ctx.default_selector()));
        }
        Ok(())
    };
    match a {
        Abstraction::Alias(name) => return Err(aliases_not_supported(name)),
        Abstraction::Index(meta) => {
            if ctx.include_regular(selector) {
                push(&meta.name, &mut out)?;
            }
        }
        Abstraction::DataStream(ds) => {
            if ctx.include_regular(selector) {
                for i in &ds.indices {
                    push(i, &mut out)?;
                }
            }
            if ctx.include_failures(selector) {
                for i in &ds.failure_indices {
                    push(i, &mut out)?;
                }
            }
        }
    }
    Ok(out)
}

/// DateMathExpressionResolver.resolveExpression: `<static\{text\}>` names
/// resolve here; placeholders (`{now/d}` and the like) are not supported
/// yet.
fn resolve_date_math(expression: &str) -> Result<String, EsException> {
    if !(expression.starts_with('<') && expression.ends_with('>')) || expression.len() < 2 {
        return Ok(expression.to_string());
    }
    let text: Vec<char> = expression.chars().collect();
    // new String(text, from, length) with length = text.length - 1: the
    // messages quote everything after '<', the closing '>' included
    let inner: String = text[1..].iter().collect();
    let parse_error = |msg: String| EsException::new("parse_exception", msg, 400);
    let mut escape = false;
    let mut before = String::new();
    for (offset, &c) in text[1..text.len() - 1].iter().enumerate() {
        let i = offset + 1;
        let escaped = escape;
        escape = false;
        if c == '\\' {
            if escaped {
                before.push(c);
            } else {
                escape = true;
            }
            continue;
        }
        match c {
            '{' if escaped => before.push(c),
            '{' => {
                return Err(EsException::not_supported(format!(
                    "date math in index name [{inner}] is not supported yet"
                )))
            }
            '}' if !escaped => {
                return Err(parse_error(format!(
                    "invalid dynamic name expression [{inner}]. invalid character at position [{i}]. `{{` and `}}` are reserved characters and should be escaped when used as part of the index name using `\\` (e.g. `\\{{text\\}}`)"
                )))
            }
            _ => before.push(c),
        }
    }
    if before.is_empty() {
        return Err(parse_error("nothing captured".into()));
    }
    Ok(before)
}

/// ProjectMetadata.findDataStreams: index -> its data stream.
pub fn data_stream_of<'p>(project: &'p Project, index: &str) -> Option<&'p str> {
    project.indices.get(index).and_then(|m| m.data_stream.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(name: &str, hidden: bool) -> IndexMeta {
        IndexMeta {
            name: name.into(),
            uuid: "u".into(),
            open: true,
            hidden,
            system: false,
            frozen: false,
            settings: Settings::new(),
            mapping: None,
            aliases: Vec::new(),
            data_stream: None,
        }
    }

    fn project() -> Project {
        let mut p = Project::default();
        for (n, h) in [("w1", false), ("w2", false), ("logs1", false), (".ds-ilm-1", true), ("h1", true)] {
            p.indices.insert(n.into(), meta(n, h));
        }
        p.indices.get_mut(".ds-ilm-1").unwrap().data_stream = Some("ilm".into());
        p.data_streams.insert(
            "ilm".into(),
            DataStreamInfo { name: "ilm".into(), hidden: true, system: false, indices: vec![".ds-ilm-1".into()], failure_indices: vec![] },
        );
        p
    }

    fn resolve(exprs: &[&str], options: IndicesOptions) -> Result<Vec<String>, EsException> {
        let exprs: Vec<String> = exprs.iter().map(|s| s.to_string()).collect();
        concrete_index_names(&project(), options, true, &exprs)
    }

    const STRICT: IndicesOptions = IndicesOptions::STRICT_EXPAND_OPEN;

    #[test]
    fn expressions_resolve_like_elasticsearch() {
        assert_eq!(resolve(&["w*", "-w2"], STRICT).unwrap(), ["w1"]);
        assert_eq!(resolve(&["-w1"], STRICT).unwrap(), Vec::<String>::new());
        assert_eq!(resolve(&["w2", "w1", "w2"], STRICT).unwrap(), ["w2", "w1"]);
        assert_eq!(resolve(&["*"], STRICT).unwrap(), ["logs1", "w1", "w2"]);
        assert_eq!(resolve(&[".ds-*"], STRICT).unwrap(), [".ds-ilm-1"]);
        assert_eq!(resolve(&["il*"], STRICT).unwrap(), Vec::<String>::new());
        assert_eq!(resolve(&["ilm"], STRICT).unwrap(), [".ds-ilm-1"]);
        assert_eq!(resolve(&["w1::data"], STRICT).unwrap(), ["w1"]);
        assert_eq!(resolve(&["<w1>"], STRICT).unwrap(), ["w1"]);
        assert_eq!(resolve(&["*", "-*"], STRICT).unwrap(), Vec::<String>::new());
        let all = IndicesOptions { include_hidden: true, ..STRICT };
        // Elasticsearch's order here is a HashSet's; this port's is by name
        assert_eq!(resolve(&["_all"], all).unwrap(), [".ds-ilm-1", "h1", "logs1", "w1", "w2"]);
    }

    #[test]
    fn delete_index_options_skip_aliases_and_data_streams() {
        // DeleteIndexRequest.DEFAULT_INDICES_OPTIONS, includeDataStreams false
        let delete = IndicesOptions {
            match_closed: true,
            allow_alias_to_multiple_indices: false,
            allow_selectors: false,
            ignore_aliases: true,
            ..STRICT
        };
        let mut p = project();
        p.aliases.insert("al".into());
        let run = |exprs: &[&str], o: IndicesOptions| {
            let exprs: Vec<String> = exprs.iter().map(|s| s.to_string()).collect();
            concrete_index_names(&p, o, false, &exprs)
        };
        // a backing index is a concrete index, not data-stream related
        assert_eq!(run(&[".ds-*"], delete).unwrap(), [".ds-ilm-1"]);
        assert_eq!(run(&[".ds-ilm-1"], delete).unwrap(), [".ds-ilm-1"]);
        let e = run(&["ilm"], delete).unwrap_err();
        assert_eq!(e.reason, "no such index [ilm]");
        assert!(e.metadata.iter().any(|(k, v)| k == "excluded_ds" && v == &["true".to_string()]));
        assert_eq!(run(&["*"], delete).unwrap(), ["logs1", "w1", "w2"]);
        let all = IndicesOptions { include_hidden: true, ..delete };
        assert_eq!(run(&["*", "-.ds-*"], all).unwrap(), ["h1", "logs1", "w1", "w2"]);
        assert_eq!(run(&["a*"], delete).unwrap(), Vec::<String>::new());
        assert_eq!(
            run(&["al"], delete).unwrap_err().reason,
            "The provided expression [al] matches an alias, specify the corresponding concrete indices instead."
        );
        assert_eq!(run(&["al", "w1"], IndicesOptions { ignore_unavailable: true, ..delete }).unwrap(), ["w1"]);
    }

    #[test]
    fn resolution_errors_match_elasticsearch() {
        assert_eq!(resolve(&["nope"], STRICT).unwrap_err().reason, "no such index [nope]");
        assert_eq!(resolve(&["_nope"], STRICT).unwrap_err().reason, "Invalid index name [_nope], must not start with '_'.");
        assert_eq!(resolve(&["w1", ""], STRICT).unwrap_err().reason, "Invalid index name [], expression cannot be empty");
        assert_eq!(resolve(&["w1", "-"], STRICT).unwrap_err().reason, "Invalid index name [], exclusion cannot be empty");
        assert_eq!(
            resolve(&["a:b", "c"], STRICT).unwrap_err().reason,
            "Cross-cluster calls are not supported in this context but remote indices were requested: [a:b]"
        );
        assert_eq!(resolve(&["w1::failures"], STRICT).unwrap_err().reason, "no such index [w1::failures]");
        assert_eq!(
            resolve(&["w1::x"], STRICT).unwrap_err().reason,
            "Invalid index name [w1::x], invalid usage of :: separator, [x] is not a recognized selector"
        );
        let strict_empty = IndicesOptions { allow_no_indices: false, ..STRICT };
        assert_eq!(resolve(&["nope*"], strict_empty).unwrap_err().reason, "no such index [nope*]");
        let lenient = IndicesOptions { ignore_unavailable: true, allow_no_indices: false, ..STRICT };
        let e = resolve(&["n1", "n2"], lenient).unwrap_err();
        assert_eq!(e.reason, "no such index [null]");
        assert_eq!(e.metadata[1], ("resource.id".to_string(), vec!["n1".to_string(), "n2".to_string()]));
        let none = IndicesOptions { match_open: false, allow_no_indices: false, ..STRICT };
        assert_eq!(resolve(&["_all"], none).unwrap_err().reason, "no such index [_all] and no indices exist");
    }
}
