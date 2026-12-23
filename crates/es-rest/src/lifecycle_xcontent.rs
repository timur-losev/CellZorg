// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   cluster/metadata/DataStreamLifecycle.java (Template.PARSER, DownsamplingRound.PARSER),
//   action/downsample/DownsampleConfig.java (SamplingMethod.fromString)
// and libs/x-content/src/main/java/org/elasticsearch/xcontent/ (ConstructingObjectParser: optional
// and required constructor arguments, the target built once all of them have arrived, else when
// the object ends;
// ObjectParser.parseValue, parseSub, assertSupports; AbstractObjectParser.parseArray).
//
// The `lifecycle` of a template's body, read token by token as
// DataStreamLifecycle.Template.PARSER reads it.

use es_index::errors::EsException;
use es_index::lifecycle_template::{DownsamplingRound, LifecycleTemplate, Resettable, SamplingMethod};
use es_index::rollover::TimeValue;

use crate::aliases::{expect_start_object, unknown_field, xcp, Cursor, Kind};

/// Template.PARSER's fields, in declaration order
const FIELDS: [&str; 5] = ["enabled", "data_retention", "downsampling", "downsampling_method", "frozen_after"];
/// DownsamplingRound.PARSER's fields, in declaration order
const ROUND_FIELDS: [&str; 2] = ["after", "fixed_interval"];

/// ObjectParser.ValueType of each field: BOOLEAN, STRING_OR_NULL,
/// OBJECT_ARRAY_OR_NULL, STRING
fn supports(field: &str, kind: Option<Kind>) -> bool {
    match field {
        "enabled" => matches!(kind, Some(Kind::Boolean | Kind::String)),
        "data_retention" | "downsampling_method" | "frozen_after" => matches!(kind, Some(Kind::String | Kind::Null)),
        "downsampling" => matches!(kind, Some(Kind::StartObject | Kind::StartArray | Kind::Null)),
        "after" | "fixed_interval" => kind == Some(Kind::String),
        _ => false,
    }
}

fn type_error(c: &Cursor, parser: &str, name: &str, kind: Option<Kind>) -> EsException {
    xcp(c.loc(), format!("[{parser}] {name} doesn't support values of type: {}", kind.map_or("null", Kind::name)))
}

/// ConstructingObjectParser: a constructor argument given twice
fn repeat_check(seen: &[&str], field: &str) -> Result<(), EsException> {
    if seen.contains(&field) {
        return Err(EsException::illegal_argument(format!("Can't repeat param [{field}]")));
    }
    Ok(())
}

/// p.textOrNull() as a ResettableValue of a TimeValue
fn time_or_reset(c: &Cursor, name: &str) -> Result<Resettable<TimeValue>, EsException> {
    if c.kind() == Some(Kind::Null) {
        return Ok(Resettable::Reset);
    }
    Ok(Resettable::Value(TimeValue::parse(&c.text()?, name)?))
}

/// DataStreamLifecycle.Template.PARSER (the data lifecycle), the parser
/// on the field's START_OBJECT.
pub(crate) fn parse_lifecycle(c: &mut Cursor) -> Result<LifecycleTemplate, EsException> {
    const P: &str = "lifecycle_template";
    expect_start_object(c, P)?;
    let mut enabled = None;
    let mut data_retention = Resettable::Undefined;
    let mut downsampling = Resettable::Undefined;
    let mut downsampling_method = Resettable::Undefined;
    let mut frozen_after = Resettable::Undefined;
    let mut seen: Vec<&'static str> = Vec::new();
    let mut built = None;
    while let Some((name, name_loc)) = c.next_field_name() {
        let kind = c.next().map(|t| t.kind);
        let Some(field) = FIELDS.iter().copied().find(|f| *f == name) else {
            return Err(xcp(name_loc, unknown_field(P, &name, &FIELDS)));
        };
        if !supports(field, kind) {
            return Err(type_error(c, P, &name, kind));
        }
        let parsed = (|| -> Result<(), EsException> {
            match field {
                "enabled" => {
                    let v = c.boolean_value()?;
                    repeat_check(&seen, field)?;
                    enabled = Some(v);
                }
                "data_retention" => {
                    let v = time_or_reset(c, "data_retention")?;
                    repeat_check(&seen, field)?;
                    data_retention = v;
                }
                "frozen_after" => {
                    let v = time_or_reset(c, "frozen_after")?;
                    repeat_check(&seen, field)?;
                    frozen_after = v;
                }
                "downsampling_method" => {
                    let v = if c.kind() == Some(Kind::Null) {
                        Resettable::Reset
                    } else {
                        Resettable::Value(SamplingMethod::from_label(&c.text()?)?)
                    };
                    repeat_check(&seen, field)?;
                    downsampling_method = v;
                }
                "downsampling" => {
                    let v = if c.kind() == Some(Kind::Null) { Resettable::Reset } else { Resettable::Value(parse_rounds(c)?) };
                    repeat_check(&seen, field)?;
                    downsampling = v;
                }
                _ => unreachable!("declared fields only"),
            }
            // constructorArg: the target is built once every argument
            // has arrived
            if seen.len() + 1 == FIELDS.len() {
                let t = build(enabled, &data_retention, &downsampling, &downsampling_method, &frozen_after)?;
                built = Some(t);
            }
            Ok(())
        })();
        if let Err(e) = parsed {
            if e.error_type == "feature_not_supported" {
                return Err(e);
            }
            return Err(xcp(c.loc(), format!("[{P}] failed to parse field [{name}]")).with_cause(e));
        }
        seen.push(field);
    }
    if let Some(t) = built {
        return Ok(t);
    }
    // finish: built when the object ends (no argument is required)
    build(enabled, &data_retention, &downsampling, &downsampling_method, &frozen_after)
}

/// buildTarget of DataStreamLifecycle.Template.PARSER
fn build(
    enabled: Option<bool>,
    data_retention: &Resettable<TimeValue>,
    downsampling: &Resettable<Vec<DownsamplingRound>>,
    downsampling_method: &Resettable<SamplingMethod>,
    frozen_after: &Resettable<TimeValue>,
) -> Result<LifecycleTemplate, EsException> {
    LifecycleTemplate::new(
        enabled.unwrap_or(true),
        data_retention.clone(),
        downsampling.clone(),
        downsampling_method.clone(),
        frozen_after.clone(),
    )
    .map_err(|e| {
        EsException::java("x_content_parse_exception", "Failed to build [lifecycle_template] after last required field arrived").with_cause(e)
    })
}

/// AbstractObjectParser.parseArray with DownsamplingRound::fromXContent:
/// the items of an array, or a single object.
fn parse_rounds(c: &mut Cursor) -> Result<Vec<DownsamplingRound>, EsException> {
    if c.kind() != Some(Kind::StartArray) {
        return Ok(vec![parse_round(c)?]);
    }
    let mut out = Vec::new();
    loop {
        match c.next().map(|t| t.kind) {
            Some(Kind::EndArray) | None => break,
            _ => out.push(parse_round(c)?),
        }
    }
    Ok(out)
}

/// DownsamplingRound.PARSER: `fixed_interval` required, `after` optional.
fn parse_round(c: &mut Cursor) -> Result<DownsamplingRound, EsException> {
    const P: &str = "downsampling_round";
    expect_start_object(c, P)?;
    let mut after = None;
    let mut fixed_interval = None;
    let mut seen: Vec<&'static str> = Vec::new();
    let mut built = None;
    while let Some((name, name_loc)) = c.next_field_name() {
        let kind = c.next().map(|t| t.kind);
        let Some(field) = ROUND_FIELDS.iter().copied().find(|f| *f == name) else {
            return Err(xcp(name_loc, unknown_field(P, &name, &ROUND_FIELDS)));
        };
        if !supports(field, kind) {
            return Err(type_error(c, P, &name, kind));
        }
        let parsed = (|| -> Result<(), EsException> {
            let text = c.text()?;
            match field {
                "after" => {
                    let v = TimeValue::parse(&text, "after")?;
                    repeat_check(&seen, field)?;
                    after = Some(v);
                }
                _ => {
                    repeat_check(&seen, field)?;
                    fixed_interval = Some(text);
                }
            }
            // constructorArg: built once both arguments have arrived
            if let (Some(a), Some(f)) = (after, fixed_interval.as_ref()) {
                built = Some(build_round(a, f.clone())?);
            }
            Ok(())
        })();
        if let Err(e) = parsed {
            return Err(xcp(c.loc(), format!("[{P}] failed to parse field [{name}]")).with_cause(e));
        }
        seen.push(field);
    }
    if let Some(r) = built {
        return Ok(r);
    }
    if fixed_interval.is_none() {
        return Err(EsException::illegal_argument("Required [fixed_interval]"));
    }
    // a round without `after` makes a template Elasticsearch cannot print
    Err(EsException::not_supported("a downsampling round without [after] is not supported"))
}

/// buildTarget of DownsamplingRound.PARSER
fn build_round(after: TimeValue, fixed_interval: String) -> Result<DownsamplingRound, EsException> {
    DownsamplingRound::new(after, fixed_interval).map_err(|e| {
        EsException::java("x_content_parse_exception", "Failed to build [downsampling_round] after last required field arrived").with_cause(e)
    })
}
