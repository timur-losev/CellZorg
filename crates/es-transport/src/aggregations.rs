// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/search/aggregations/:
//   AggregatorFactories.java (Builder: its stream form)
//   AbstractAggregationBuilder.java, support/ValuesSourceAggregationBuilder.java,
//     support/ValueType.java (ids and preferred names)
//   bucket/terms/TermsAggregationBuilder.java, bucket/terms/TermsAggregator.java
//     (BucketCountThresholds), bucket/terms/IncludeExclude.java, Aggregator.java
//     (SubAggCollectionMode), InternalOrder.java (Streams, isKeyOrder, isCountDesc)
//   metrics/{Min,Max,Sum,Avg,ValueCount,Stats}AggregationBuilder.java
//   InternalAggregation.java (writeTo, writeSize), InternalAggregations.java
//   bucket/terms/{InternalTerms,InternalMappedTerms,StringTerms,LongTerms,DoubleTerms,
//     UnmappedTerms}.java
//   metrics/{InternalNumericMetricsAggregation,Min,Max,Sum,InternalAvg,InternalValueCount,
//     InternalStats}.java
// and server/src/main/java/org/elasticsearch/common/io/stream/DelayableWriteable.java
//   (the compressed form a node's partially reduced aggregations travel in)
//
// The aggregations of a search source a joined coordinating node sends
// (the `terms` bucket aggregation and the min, max, sum, avg, value_count
// and stats metrics, at any depth), and the aggregation results this node
// answers with (InternalAggregation's named writeables). Any other
// aggregation, a pipeline aggregation and a script are refused by name.

use es_codec::stream::{Generic, StreamError, StreamIn, StreamOut};

use crate::search::{not_supported, Result};
use crate::search_phases::DocValueFormat;
use crate::version::TransportVersion;

/// ValueType's ids and preferred names
const VALUE_TYPES: [(u8, &str); 10] = [
    (1, "string"),
    (2, "long"),
    (3, "double"),
    (4, "number"),
    (5, "date"),
    (6, "ip"),
    (7, "numeric"),
    (8, "geo_point"),
    (9, "boolean"),
    (10, "range"),
];

/// SubAggCollectionMode's names, by ordinal
const COLLECT_MODES: [&str; 2] = ["depth_first", "breadth_first"];

/// AggregatorFactories.Builder: the aggregations of one level, in order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AggregationTree {
    pub aggs: Vec<AggregationBuilder>,
}

impl AggregationTree {
    /// Builder(StreamInput), refusing pipeline aggregations
    pub fn read(input: &mut StreamIn<'_>) -> Result<AggregationTree> {
        let n = input.read_vint()?;
        let mut aggs = Vec::new();
        for _ in 0..n.max(0) {
            aggs.push(AggregationBuilder::read(input)?);
        }
        if input.read_vint()? > 0 {
            let name = input.read_string()?;
            return not_supported(format!("the [{name}] pipeline aggregation"));
        }
        Ok(AggregationTree { aggs })
    }

    pub fn write(&self, out: &mut StreamOut) {
        out.write_vint(self.aggs.len() as i32);
        self.aggs.iter().for_each(|a| a.write(out));
        // no pipeline aggregations
        out.write_vint(0);
    }
}

/// An AggregationBuilder: its name, sub-aggregations, metadata (a generic
/// map, or null) and kind.
#[derive(Debug, Clone, PartialEq)]
pub struct AggregationBuilder {
    pub name: String,
    pub subs: AggregationTree,
    pub metadata: Generic,
    pub kind: BuilderKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BuilderKind {
    Terms(Box<TermsBuilder>),
    Metric { ty: MetricType, source: ValuesSource },
}

/// The numeric metrics, each a ValuesSourceAggregationBuilder without
/// state of its own
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetricType {
    Min,
    Max,
    Sum,
    Avg,
    ValueCount,
    Stats,
}

impl MetricType {
    /// The builder's NAME (also the result's writeable name)
    pub fn name(self) -> &'static str {
        match self {
            MetricType::Min => "min",
            MetricType::Max => "max",
            MetricType::Sum => "sum",
            MetricType::Avg => "avg",
            MetricType::ValueCount => "value_count",
            MetricType::Stats => "stats",
        }
    }

    fn of(name: &str) -> Option<MetricType> {
        [MetricType::Min, MetricType::Max, MetricType::Sum, MetricType::Avg, MetricType::ValueCount, MetricType::Stats]
            .into_iter()
            .find(|t| t.name() == name)
    }

    /// serializeTargetValueType: value_count writes the (always null)
    /// target value type, as terms does
    fn serializes_target_value_type(self) -> bool {
        self == MetricType::ValueCount
    }
}

impl AggregationBuilder {
    /// StreamInput.readNamedWriteable(AggregationBuilder.class)
    fn read(input: &mut StreamIn<'_>) -> Result<AggregationBuilder> {
        let ty = input.read_string()?;
        let metric = MetricType::of(&ty);
        if ty != "terms" && metric.is_none() {
            return not_supported(format!("the [{ty}] aggregation"));
        }
        // AbstractAggregationBuilder(StreamInput)
        let name = input.read_string()?;
        let subs = AggregationTree::read(input)?;
        let metadata = input.read_generic()?;
        let kind = match metric {
            Some(m) => {
                let source = ValuesSource::read(input, m.serializes_target_value_type(), m.name())?;
                BuilderKind::Metric { ty: m, source }
            }
            None => BuilderKind::Terms(Box::new(TermsBuilder::read(input)?)),
        };
        Ok(AggregationBuilder { name, subs, metadata, kind })
    }

    fn write(&self, out: &mut StreamOut) {
        match &self.kind {
            BuilderKind::Terms(_) => out.write_string("terms"),
            BuilderKind::Metric { ty, .. } => out.write_string(ty.name()),
        }
        out.write_string(&self.name);
        self.subs.write(out);
        out.write_generic(&self.metadata);
        match &self.kind {
            BuilderKind::Terms(t) => t.write(out),
            BuilderKind::Metric { ty, source } => source.write(out, ty.serializes_target_value_type()),
        }
    }
}

/// The values source of a ValuesSourceAggregationBuilder: its field, the
/// value type hint (a ValueType id), format, missing value and time zone
/// id. Scripts are refused.
#[derive(Debug, Clone, PartialEq)]
pub struct ValuesSource {
    pub field: Option<String>,
    pub value_type: Option<u8>,
    pub format: Option<String>,
    pub missing: Generic,
    pub time_zone: Option<String>,
}

/// ValueType.readFromStream
fn read_value_type(input: &mut StreamIn<'_>) -> Result<u8> {
    let id = input.read_byte()?;
    if value_type_name(id).is_none() {
        return Err(StreamError(format!("No ValueType found for id [{id}]")).into());
    }
    Ok(id)
}

/// ValueType.getPreferredName of an id
pub fn value_type_name(id: u8) -> Option<&'static str> {
    VALUE_TYPES.iter().find(|(i, _)| *i == id).map(|(_, n)| *n)
}

impl ValuesSource {
    fn read(input: &mut StreamIn<'_>, target_value_type: bool, agg: &str) -> Result<ValuesSource> {
        if target_value_type && input.read_bool()? {
            // always null (the builder asserts it)
            let id = read_value_type(input)?;
            return not_supported(format!("the target value type [{}] of a [{agg}] aggregation", value_type_name(id).unwrap_or("")));
        }
        let field = input.read_optional_string()?;
        if input.read_bool()? {
            return not_supported(format!("the script of a [{agg}] aggregation"));
        }
        let value_type = if input.read_bool()? { Some(read_value_type(input)?) } else { None };
        let format = input.read_optional_string()?;
        let missing = input.read_generic()?;
        let time_zone = if input.read_bool()? { Some(input.read_string()?) } else { None };
        Ok(ValuesSource { field, value_type, format, missing, time_zone })
    }

    fn write(&self, out: &mut StreamOut, target_value_type: bool) {
        if target_value_type {
            out.write_bool(false);
        }
        out.write_optional_string(self.field.as_deref());
        // no script
        out.write_bool(false);
        out.write_bool(self.value_type.is_some());
        if let Some(id) = self.value_type {
            out.write_byte(id);
        }
        out.write_optional_string(self.format.as_deref());
        out.write_generic(&self.missing);
        out.write_bool(self.time_zone.is_some());
        if let Some(z) = &self.time_zone {
            out.write_string(z);
        }
    }
}

/// TermsAggregationBuilder's own state
#[derive(Debug, Clone, PartialEq)]
pub struct TermsBuilder {
    pub source: ValuesSource,
    /// BucketCountThresholds
    pub required_size: i32,
    /// -1: unset
    pub shard_size: i32,
    pub min_doc_count: i64,
    pub shard_min_doc_count: i64,
    /// SubAggCollectionMode's name
    pub collect_mode: Option<&'static str>,
    pub execution_hint: Option<String>,
    pub include_exclude: Option<IncludeExclude>,
    pub order: BucketOrder,
    pub show_term_doc_count_error: bool,
    pub exclude_deleted_docs: bool,
}

impl TermsBuilder {
    fn read(input: &mut StreamIn<'_>) -> Result<TermsBuilder> {
        let source = ValuesSource::read(input, true, "terms")?;
        let required_size = input.read_int()?;
        let shard_size = input.read_int()?;
        let min_doc_count = input.read_long()?;
        let shard_min_doc_count = input.read_long()?;
        let collect_mode = if input.read_bool()? { Some(COLLECT_MODES[input.read_enum(COLLECT_MODES.len())?]) } else { None };
        let execution_hint = input.read_optional_string()?;
        let include_exclude = if input.read_bool()? { Some(IncludeExclude::read(input)?) } else { None };
        let order = BucketOrder::read(input)?;
        let show_term_doc_count_error = input.read_bool()?;
        let exclude_deleted_docs = input.read_bool()?;
        Ok(TermsBuilder {
            source,
            required_size,
            shard_size,
            min_doc_count,
            shard_min_doc_count,
            collect_mode,
            execution_hint,
            include_exclude,
            order,
            show_term_doc_count_error,
            exclude_deleted_docs,
        })
    }

    fn write(&self, out: &mut StreamOut) {
        self.source.write(out, true);
        out.write_int(self.required_size);
        out.write_int(self.shard_size);
        out.write_long(self.min_doc_count);
        out.write_long(self.shard_min_doc_count);
        out.write_bool(self.collect_mode.is_some());
        if let Some(m) = self.collect_mode {
            out.write_enum(COLLECT_MODES.iter().position(|x| *x == m).expect("a collect mode"));
        }
        out.write_optional_string(self.execution_hint.as_deref());
        out.write_bool(self.include_exclude.is_some());
        if let Some(ie) = &self.include_exclude {
            ie.write(out);
        }
        self.order.write(out);
        out.write_bool(self.show_term_doc_count_error);
        out.write_bool(self.exclude_deleted_docs);
    }
}

/// IncludeExclude: the include and exclude regular expressions (as
/// written), or the include and exclude terms (sorted, as bytes), and the
/// partitions
#[derive(Debug, Clone, PartialEq)]
pub struct IncludeExclude {
    /// the regular expressions, when the filter is regex based
    pub regex: Option<(Option<String>, Option<String>)>,
    pub include_values: Option<Vec<Vec<u8>>>,
    pub exclude_values: Option<Vec<Vec<u8>>>,
    pub num_partitions: i32,
    pub partition: i32,
}

fn read_terms(input: &mut StreamIn<'_>) -> Result<Option<Vec<Vec<u8>>>> {
    if !input.read_bool()? {
        return Ok(None);
    }
    let n = input.read_vint()?;
    let mut terms = Vec::new();
    for _ in 0..n.max(0) {
        terms.push(input.read_byte_array()?);
    }
    // a TreeSet of BytesRef: sorted (unsigned bytes), no duplicates
    terms.sort();
    terms.dedup();
    Ok(Some(terms))
}

fn write_terms(terms: Option<&[Vec<u8>]>, out: &mut StreamOut) {
    out.write_bool(terms.is_some());
    if let Some(t) = terms {
        out.write_vint(t.len() as i32);
        t.iter().for_each(|b| out.write_byte_array(b));
    }
}

impl IncludeExclude {
    fn read(input: &mut StreamIn<'_>) -> Result<IncludeExclude> {
        let regex = if input.read_bool()? { Some((input.read_optional_string()?, input.read_optional_string()?)) } else { None };
        let include_values = read_terms(input)?;
        let exclude_values = read_terms(input)?;
        let num_partitions = input.read_vint()?;
        let partition = input.read_vint()?;
        Ok(IncludeExclude { regex, include_values, exclude_values, num_partitions, partition })
    }

    fn write(&self, out: &mut StreamOut) {
        out.write_bool(self.regex.is_some());
        if let Some((include, exclude)) = &self.regex {
            out.write_optional_string(include.as_deref());
            out.write_optional_string(exclude.as_deref());
        }
        write_terms(self.include_values.as_deref(), out);
        write_terms(self.exclude_values.as_deref(), out);
        out.write_vint(self.num_partitions);
        out.write_vint(self.partition);
    }
}

/// A BucketOrder (InternalOrder): by doc count, by key, by a
/// sub-aggregation's value, or compound
#[derive(Debug, Clone, PartialEq)]
pub enum BucketOrder {
    CountDesc,
    CountAsc,
    KeyDesc,
    KeyAsc,
    Aggregation { path: String, asc: bool },
    Compound(Vec<BucketOrder>),
}

impl BucketOrder {
    /// InternalOrder.Streams.readOrder
    pub fn read(input: &mut StreamIn<'_>) -> Result<BucketOrder> {
        let id = input.read_byte()? as i8;
        Ok(match id {
            1 => BucketOrder::CountDesc,
            2 => BucketOrder::CountAsc,
            3 => BucketOrder::KeyDesc,
            4 => BucketOrder::KeyAsc,
            0 => {
                let asc = input.read_bool()?;
                BucketOrder::Aggregation { path: input.read_string()?, asc }
            }
            -1 => {
                let n = input.read_vint()?;
                let mut orders = Vec::new();
                for _ in 0..n.max(0) {
                    orders.push(BucketOrder::read(input)?);
                }
                BucketOrder::Compound(orders)
            }
            other => return Err(StreamError(format!("unknown order id [{other}]")).into()),
        })
    }

    /// InternalOrder.Streams.writeOrder
    pub fn write(&self, out: &mut StreamOut) {
        match self {
            BucketOrder::CountDesc => out.write_byte(1),
            BucketOrder::CountAsc => out.write_byte(2),
            BucketOrder::KeyDesc => out.write_byte(3),
            BucketOrder::KeyAsc => out.write_byte(4),
            BucketOrder::Aggregation { path, asc } => {
                out.write_byte(0);
                out.write_bool(*asc);
                out.write_string(path);
            }
            BucketOrder::Compound(orders) => {
                out.write_byte(-1i8 as u8);
                out.write_vint(orders.len() as i32);
                orders.iter().for_each(|o| o.write(out));
            }
        }
    }

    /// isOrder: the order itself, or a compound order's first element
    fn first(&self) -> &BucketOrder {
        match self {
            BucketOrder::Compound(orders) => orders.first().unwrap_or(self),
            other => other,
        }
    }

    /// InternalOrder.isKeyOrder
    pub fn is_key_order(&self) -> bool {
        matches!(self.first(), BucketOrder::KeyAsc | BucketOrder::KeyDesc)
    }

    /// InternalOrder.isKeyAsc
    pub fn is_key_asc(&self) -> bool {
        matches!(self.first(), BucketOrder::KeyAsc)
    }

    /// InternalOrder.isCountDesc
    pub fn is_count_desc(&self) -> bool {
        matches!(self.first(), BucketOrder::CountDesc)
    }
}

/// An aggregation result (an InternalAggregation named writeable): its
/// name, metadata (a generic map, or null) and body.
#[derive(Debug, Clone, PartialEq)]
pub struct InternalAggregation {
    pub name: String,
    pub metadata: Generic,
    pub body: InternalBody,
}

#[derive(Debug, Clone, PartialEq)]
pub enum InternalBody {
    /// StringTerms, LongTerms, DoubleTerms and UnmappedTerms
    Terms(Box<InternalTerms>),
    /// Min and Max: `non_empty` (not written) whether it was built from
    /// values, which lets it lead a reduction (a result read off the
    /// wire: a value or a format other than RAW)
    Min { format: DocValueFormat, value: f64, non_empty: bool },
    Max { format: DocValueFormat, value: f64, non_empty: bool },
    Sum { format: DocValueFormat, value: f64 },
    Avg { format: DocValueFormat, sum: f64, count: i64 },
    ValueCount(i64),
    Stats { format: DocValueFormat, count: i64, min: f64, max: f64, sum: f64 },
}

/// InternalTerms: the orders, required size and min doc count, then the
/// mapped terms' state (none: UnmappedTerms)
#[derive(Debug, Clone, PartialEq)]
pub struct InternalTerms {
    pub reduce_order: BucketOrder,
    pub order: BucketOrder,
    /// Integer.MAX_VALUE written as 0
    pub required_size: i32,
    pub min_doc_count: i64,
    pub mapped: Option<MappedTerms>,
}

/// The kind of a mapped terms result, by its keys
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TermsKind {
    /// StringTerms ("sterms")
    String,
    /// LongTerms ("lterms")
    Long,
    /// DoubleTerms ("dterms")
    Double,
}

/// InternalMappedTerms' state
#[derive(Debug, Clone, PartialEq)]
pub struct MappedTerms {
    pub kind: TermsKind,
    pub doc_count_error: Option<i64>,
    pub format: DocValueFormat,
    pub shard_size: i32,
    pub show_term_doc_count_error: bool,
    pub other_doc_count: i64,
    pub buckets: Vec<TermsBucket>,
}

/// A terms bucket's key: a StringTerms term's bytes, a LongTerms long, a
/// DoubleTerms double
#[derive(Debug, Clone, PartialEq)]
pub enum TermKey {
    Bytes(Vec<u8>),
    Long(i64),
    Double(f64),
}

#[derive(Debug, Clone, PartialEq)]
pub struct TermsBucket {
    pub doc_count: i64,
    /// written only with show_term_doc_count_error
    pub doc_count_error: i64,
    pub aggs: Vec<InternalAggregation>,
    pub key: TermKey,
}

/// InternalAggregation.writeSize: Integer.MAX_VALUE as 0
fn write_size(size: i32, out: &mut StreamOut) {
    out.write_vint(if size == i32::MAX { 0 } else { size });
}

impl InternalAggregation {
    /// The writeable name
    pub fn writeable_name(&self) -> &'static str {
        match &self.body {
            InternalBody::Terms(t) => match &t.mapped {
                None => "umterms",
                Some(m) => match m.kind {
                    TermsKind::String => "sterms",
                    TermsKind::Long => "lterms",
                    TermsKind::Double => "dterms",
                },
            },
            InternalBody::Min { .. } => "min",
            InternalBody::Max { .. } => "max",
            InternalBody::Sum { .. } => "sum",
            InternalBody::Avg { .. } => "avg",
            InternalBody::ValueCount(_) => "value_count",
            InternalBody::Stats { .. } => "stats",
        }
    }

    /// StreamOutput.writeNamedWriteable
    fn write(&self, out: &mut StreamOut) {
        out.write_string(self.writeable_name());
        out.write_string(&self.name);
        out.write_generic(&self.metadata);
        match &self.body {
            InternalBody::Terms(t) => t.write(out),
            InternalBody::Min { format, value, .. } | InternalBody::Max { format, value, .. } | InternalBody::Sum { format, value } => {
                format.write(out);
                out.write_double(*value);
            }
            InternalBody::Avg { format, sum, count } => {
                format.write(out);
                out.write_double(*sum);
                out.write_vlong(*count);
            }
            InternalBody::ValueCount(v) => out.write_vlong(*v),
            InternalBody::Stats { format, count, min, max, sum } => {
                format.write(out);
                out.write_vlong(*count);
                out.write_double(*min);
                out.write_double(*max);
                out.write_double(*sum);
            }
        }
    }
}

impl InternalTerms {
    fn write(&self, out: &mut StreamOut) {
        self.reduce_order.write(out);
        self.order.write(out);
        write_size(self.required_size, out);
        out.write_vlong(self.min_doc_count);
        let Some(m) = &self.mapped else { return };
        match m.doc_count_error {
            Some(e) => {
                out.write_bool(true);
                out.write_zlong(e);
            }
            None => out.write_bool(false),
        }
        m.format.write(out);
        write_size(m.shard_size, out);
        out.write_bool(m.show_term_doc_count_error);
        out.write_vlong(m.other_doc_count);
        out.write_vint(m.buckets.len() as i32);
        for b in &m.buckets {
            out.write_vlong(b.doc_count);
            if m.show_term_doc_count_error {
                out.write_long(b.doc_count_error);
            }
            write_aggregations(&b.aggs, out);
            match &b.key {
                TermKey::Bytes(t) => out.write_byte_array(t),
                TermKey::Long(v) => out.write_long(*v),
                TermKey::Double(v) => out.write_double(*v),
            }
        }
    }
}

/// InternalAggregations.writeTo: the results as named writeables
pub fn write_aggregations(aggs: &[InternalAggregation], out: &mut StreamOut) {
    out.write_vint(aggs.len() as i32);
    aggs.iter().for_each(|a| a.write(out));
}

/// A node's partially reduced aggregations as its merge result carries
/// them (DelayableWriteable.referencing(...).writeTo): the length of the
/// compressed bytes, the uncompressed size, then the DEFLATE compressed
/// InternalAggregations. Returns the uncompressed size (the merge result's
/// estimated size).
pub fn write_delayable_aggregations(aggs: &[InternalAggregation], out: &mut StreamOut, version: TransportVersion) -> Result<i64> {
    if !version.supports(TransportVersion::from_name("delayable_writeable_uncompressed_size"))
        || !version.supports(TransportVersion::from_name("batched_query_execution_delayable_writeable"))
    {
        return not_supported("aggregations for a node of an older transport version");
    }
    let mut plain = StreamOut::new();
    write_aggregations(aggs, &mut plain);
    let plain = plain.into_bytes();
    let compressed = crate::compression::compress_deflate(&plain);
    out.write_int(compressed.len() as i32);
    out.write_vlong(plain.len() as i64);
    out.write_bytes(&compressed);
    Ok(plain.len() as i64)
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    fn round_trip(tree: &AggregationTree) -> AggregationTree {
        let mut out = StreamOut::new();
        tree.write(&mut out);
        let bytes = out.into_bytes();
        let mut input = StreamIn::new(&bytes);
        let read = AggregationTree::read(&mut input).expect("reads");
        assert_eq!(input.remaining(), 0);
        read
    }

    #[test]
    fn a_terms_tree_with_metrics_round_trips() {
        let metric = |ty, name: &str| AggregationBuilder {
            name: name.to_string(),
            subs: AggregationTree::default(),
            metadata: Generic::Null,
            kind: BuilderKind::Metric {
                ty,
                source: ValuesSource { field: Some("n".into()), value_type: None, format: None, missing: Generic::Null, time_zone: None },
            },
        };
        let tree = AggregationTree {
            aggs: vec![AggregationBuilder {
                name: "t".into(),
                subs: AggregationTree { aggs: vec![metric(MetricType::ValueCount, "c"), metric(MetricType::Stats, "s")] },
                metadata: Generic::Null,
                kind: BuilderKind::Terms(Box::new(TermsBuilder {
                    source: ValuesSource {
                        field: Some("k".into()),
                        value_type: Some(1),
                        format: None,
                        missing: Generic::Null,
                        time_zone: Some("Z".into()),
                    },
                    required_size: 10,
                    shard_size: -1,
                    min_doc_count: 1,
                    shard_min_doc_count: 0,
                    collect_mode: Some("breadth_first"),
                    execution_hint: None,
                    include_exclude: Some(IncludeExclude {
                        regex: None,
                        include_values: Some(vec![b"b".to_vec(), b"a".to_vec()]),
                        exclude_values: None,
                        num_partitions: 0,
                        partition: 0,
                    }),
                    order: BucketOrder::Compound(vec![BucketOrder::CountDesc, BucketOrder::KeyAsc]),
                    show_term_doc_count_error: false,
                    exclude_deleted_docs: false,
                })),
            }],
        };
        let read = round_trip(&tree);
        let BuilderKind::Terms(t) = &read.aggs[0].kind else { panic!("terms") };
        // the include terms come back sorted
        assert_eq!(t.include_exclude.as_ref().unwrap().include_values, Some(vec![b"a".to_vec(), b"b".to_vec()]));
        assert_eq!(read.aggs[0].subs, tree.aggs[0].subs);
        assert!(t.order.is_count_desc() && !t.order.is_key_order());
    }

    #[test]
    fn other_aggregations_and_pipelines_are_refused_by_name() {
        let mut out = StreamOut::new();
        out.write_vint(1);
        out.write_string("cardinality");
        let bytes = out.into_bytes();
        let e = AggregationTree::read(&mut StreamIn::new(&bytes)).unwrap_err();
        assert_eq!(e.to_string(), "the [cardinality] aggregation over the transport protocol is not supported yet");
        let mut out = StreamOut::new();
        out.write_vint(0);
        out.write_vint(1);
        out.write_string("max_bucket");
        let bytes = out.into_bytes();
        let e = AggregationTree::read(&mut StreamIn::new(&bytes)).unwrap_err();
        assert_eq!(e.to_string(), "the [max_bucket] pipeline aggregation over the transport protocol is not supported yet");
    }

    #[allow(clippy::too_many_arguments)]
    fn string_terms(
        name: &str,
        metadata: Generic,
        required: i32,
        shard_size: i32,
        show: bool,
        error: i64,
        other: i64,
        buckets: Vec<(&str, i64, i64)>,
    ) -> InternalAggregation {
        InternalAggregation {
            name: name.into(),
            metadata,
            body: InternalBody::Terms(Box::new(InternalTerms {
                reduce_order: BucketOrder::KeyAsc,
                order: BucketOrder::Compound(vec![BucketOrder::CountDesc, BucketOrder::KeyAsc]),
                required_size: required,
                min_doc_count: 1,
                mapped: Some(MappedTerms {
                    kind: TermsKind::String,
                    doc_count_error: Some(error),
                    format: DocValueFormat::Raw,
                    shard_size,
                    show_term_doc_count_error: show,
                    other_doc_count: other,
                    buckets: buckets
                        .into_iter()
                        .map(|(k, count, err)| TermsBucket {
                            doc_count: count,
                            doc_count_error: err,
                            aggs: Vec::new(),
                            key: TermKey::Bytes(k.as_bytes().to_vec()),
                        })
                        .collect(),
                }),
            })),
        }
    }

    fn written(aggs: &[InternalAggregation]) -> Vec<u8> {
        let mut out = StreamOut::new();
        write_aggregations(aggs, &mut out);
        out.into_bytes()
    }

    #[test]
    fn partially_reduced_terms_with_their_errors_are_written_as_a_data_node_writes_them() {
        // a node's reduction of three shards' `size: 2, shard_size: 2,
        // show_term_doc_count_error` terms (captured from Elasticsearch)
        let terms = string_terms("a", Generic::Null, 2, 2, true, 15, 16, vec![("k0", 5, 10), ("k1", 4, 11), ("k2", 13, 4), ("k4", 10, 5)]);
        assert_eq!(written(&[terms]), include_bytes!("../testdata/aggregations_terms_error.bin").to_vec());
    }

    #[test]
    fn metadata_and_metrics_are_written_as_a_data_node_writes_them() {
        let map = |k: &str, v: Generic| Generic::Map { linked: false, entries: vec![(Generic::String(k.into()), v)] };
        let max = InternalAggregation {
            name: "m".into(),
            metadata: map("z", Generic::Bool(true)),
            body: InternalBody::Max { format: DocValueFormat::Raw, value: 12.0, non_empty: true },
        };
        let terms = string_terms(
            "a",
            map("x", Generic::List(vec![Generic::Int(1), Generic::String("y".into())])),
            1,
            11,
            false,
            0,
            0,
            vec![("k0", 7, 0), ("k1", 13, 0), ("k2", 14, 0), ("k4", 14, 0)],
        );
        assert_eq!(written(&[max, terms]), include_bytes!("../testdata/aggregations_meta.bin").to_vec());
    }

    #[test]
    fn delayable_aggregations_inflate_to_the_plain_form() {
        let aggs = vec![InternalAggregation {
            name: "m".into(),
            metadata: Generic::Null,
            body: InternalBody::Stats { format: DocValueFormat::Raw, count: 3, min: 1.0, max: 5.0, sum: 9.0 },
        }];
        let mut out = StreamOut::new();
        let size = write_delayable_aggregations(&aggs, &mut out, TransportVersion::current()).expect("writes");
        let bytes = out.into_bytes();
        let mut input = StreamIn::new(&bytes);
        let len = input.read_int().unwrap() as usize;
        assert_eq!(input.read_vlong().unwrap(), size);
        let plain = crate::compression::decompress(input.read_bytes(len).unwrap()).expect("inflates");
        let mut expected = StreamOut::new();
        write_aggregations(&aggs, &mut expected);
        assert_eq!(plain, expected.into_bytes());
        assert_eq!(plain.len() as i64, size);
    }
}
