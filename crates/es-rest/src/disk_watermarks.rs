// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   cluster/routing/allocation/DiskThresholdSettings.java (the watermark and
//     max headroom settings, WatermarkValidator, getFreeBytesThreshold,
//     describeThreshold),
//   common/unit/RelativeByteSizeValue.java (parseRelativeByteSizeValue,
//     calculateValue, getStringRep),
//   common/unit/RatioValue.java (parseRatioValue, formatNoTrailingZeros)
//
// The disk watermarks: how much of a data path's disk may be used before
// new shards stop coming (low), shards move away (high) and indices turn
// read-only (flood stage). In Elasticsearch they are dynamic cluster
// settings; this node takes them as node settings at startup (`-E`) and
// the cluster settings API does not change them (DIVERGENCES D-0036).
// A watermark set explicitly has no max headroom (its default is -1 once
// the watermark exists); the max headroom settings themselves are not
// taken.

use es_index::byte_size::{parse_bytes_size_value, ByteSizeValue, Unit};

pub const LOW_KEY: &str = "cluster.routing.allocation.disk.watermark.low";
pub const HIGH_KEY: &str = "cluster.routing.allocation.disk.watermark.high";
pub const FLOOD_STAGE_KEY: &str = "cluster.routing.allocation.disk.watermark.flood_stage";
const LOW_MAX_HEADROOM_KEY: &str = "cluster.routing.allocation.disk.watermark.low.max_headroom";
const HIGH_MAX_HEADROOM_KEY: &str = "cluster.routing.allocation.disk.watermark.high.max_headroom";
const FLOOD_STAGE_MAX_HEADROOM_KEY: &str = "cluster.routing.allocation.disk.watermark.flood_stage.max_headroom";

/// RelativeByteSizeValue: a percentage of the disk, or absolute bytes
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Relative {
    Percent(f64),
    Absolute(ByteSizeValue),
}

impl Relative {
    /// RelativeByteSizeValue.parseRelativeByteSizeValue
    fn parse(value: &str, key: &str) -> Result<Relative, String> {
        if !value.ends_with('b') {
            if let Some(percent) = parse_ratio(value) {
                return Ok(if percent != 0.0 || value.ends_with('%') {
                    Relative::Percent(percent)
                } else {
                    Relative::Absolute(ByteSizeValue::ZERO)
                });
            }
        }
        parse_bytes_size_value(value, key)
            .map(Relative::Absolute)
            .map_err(|_| format!("unable to parse [{key}={value}] as either percentage or bytes"))
    }

    /// getStringRep
    pub(crate) fn string_rep(&self) -> String {
        match self {
            Relative::Percent(p) => format!("{}%", format_no_trailing_zeros(*p)),
            Relative::Absolute(b) => b.string_rep(),
        }
    }
}

/// RatioValue.parseRatioValue between 0% and 100%: the percentage, None
/// when the text is no ratio or percentage (or out of bounds)
fn parse_ratio(value: &str) -> Option<f64> {
    let java_double = |s: &str| s.trim_matches(|c: char| c <= ' ').parse::<f64>().ok();
    if let Some(p) = value.strip_suffix('%') {
        let percent = java_double(p)?;
        (0.0..=100.0).contains(&percent).then_some(percent.abs())
    } else {
        let ratio = java_double(value)?;
        (0.0..=1.0).contains(&ratio).then_some(100.0 * ratio.abs())
    }
}

/// RatioValue.formatNoTrailingZeros
fn format_no_trailing_zeros(value: f64) -> String {
    if value == (value as i64) as f64 {
        (value as i64).to_string()
    } else {
        es_data::java_fmt::java_double(value)
    }
}

/// One stage's watermark and its max headroom (None: -1, no headroom)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stage {
    pub watermark: Relative,
    pub max_headroom: Option<ByteSizeValue>,
    key: &'static str,
    headroom_key: &'static str,
}

impl Stage {
    fn default(percent: f64, headroom_gb: i64, key: &'static str, headroom_key: &'static str) -> Stage {
        Stage {
            watermark: Relative::Percent(percent),
            max_headroom: Some(ByteSizeValue { bytes: headroom_gb * Unit::Gb.to_bytes(), desired_unit: Unit::Gb }),
            key,
            headroom_key,
        }
    }

    /// RelativeByteSizeValue.calculateValue(total, maxHeadroom)
    fn used_bytes(&self, total: i64, with_headroom: bool) -> i64 {
        match self.watermark {
            Relative::Absolute(b) => b.bytes,
            Relative::Percent(p) => {
                let ratio_bytes = (total as f64 * p / 100.0).ceil() as i64;
                match self.max_headroom.filter(|_| with_headroom) {
                    Some(h) => ratio_bytes.max(total - h.bytes),
                    None => ratio_bytes,
                }
            }
        }
    }

    /// DiskThresholdSettings.getFreeBytesThreshold: the free bytes the
    /// stage requires on a disk of `total` bytes
    pub fn free_bytes_threshold(&self, total: i64) -> i64 {
        match self.watermark {
            Relative::Absolute(b) => b.bytes,
            Relative::Percent(_) => total - self.used_bytes(total, true),
        }
    }

    /// DiskThresholdSettings.describeThreshold(..., includeSettingKey=true)
    pub fn describe(&self, total: i64) -> String {
        match self.watermark {
            Relative::Absolute(_) => format!("{}={}", self.key, self.watermark.string_rep()),
            Relative::Percent(_) if self.used_bytes(total, true) == self.used_bytes(total, false) => {
                format!("{}={}", self.key, self.watermark.string_rep())
            }
            Relative::Percent(_) => {
                let headroom = self.max_headroom.map_or_else(|| "-1".to_string(), |h| h.string_rep());
                format!("{}={headroom}", self.headroom_key)
            }
        }
    }
}

/// DiskThresholdSettings' watermarks
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DiskWatermarks {
    pub low: Stage,
    pub high: Stage,
    pub flood_stage: Stage,
}

impl Default for DiskWatermarks {
    fn default() -> Self {
        DiskWatermarks {
            low: Stage::default(85.0, 200, LOW_KEY, LOW_MAX_HEADROOM_KEY),
            high: Stage::default(90.0, 150, HIGH_KEY, HIGH_MAX_HEADROOM_KEY),
            flood_stage: Stage::default(95.0, 100, FLOOD_STAGE_KEY, FLOOD_STAGE_MAX_HEADROOM_KEY),
        }
    }
}

impl DiskWatermarks {
    /// Set a watermark node setting (its max headroom then defaults to -1).
    pub fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
        let stage = match key {
            LOW_KEY => &mut self.low,
            HIGH_KEY => &mut self.high,
            _ => &mut self.flood_stage,
        };
        stage.watermark = Relative::parse(value, key)?;
        stage.max_headroom = None;
        Ok(())
    }

    /// WatermarkValidator: the stages ordered, all percentages or all bytes
    pub fn validate(&self) -> Result<(), String> {
        let (low, high, flood) = (self.low.watermark, self.high.watermark, self.flood_stage.watermark);
        let rep = |r: Relative| r.string_rep();
        match (low, high, flood) {
            (Relative::Percent(l), Relative::Percent(h), Relative::Percent(f)) => {
                if l > h {
                    return Err(format!("low disk watermark [{}] more than high disk watermark [{}]", rep(low), rep(high)));
                }
                if h > f {
                    return Err(format!(
                        "high disk watermark [{}] more than flood stage disk watermark [{}]",
                        rep(high),
                        rep(flood)
                    ));
                }
                Ok(())
            }
            (Relative::Absolute(l), Relative::Absolute(h), Relative::Absolute(f)) => {
                if l.bytes < h.bytes {
                    return Err(format!("low disk watermark [{}] less than high disk watermark [{}]", rep(low), rep(high)));
                }
                if h.bytes < f.bytes {
                    return Err(format!(
                        "high disk watermark [{}] less than flood stage disk watermark [{}]",
                        rep(high),
                        rep(flood)
                    ));
                }
                Ok(())
            }
            _ => Err(format!(
                "unable to consistently parse [{LOW_KEY}={}], [{HIGH_KEY}={}], and [{FLOOD_STAGE_KEY}={}] as percentage or bytes",
                rep(low),
                rep(high),
                rep(flood)
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: i64 = 1024 * 1024 * 1024;

    #[test]
    fn defaults_follow_their_headroom() {
        let w = DiskWatermarks::default();
        assert_eq!(w.low.free_bytes_threshold(100 * GB), 15 * GB);
        assert_eq!(w.low.describe(100 * GB), "cluster.routing.allocation.disk.watermark.low=85%");
        assert_eq!(w.high.free_bytes_threshold(4000 * GB), 150 * GB);
        assert_eq!(w.high.describe(4000 * GB), "cluster.routing.allocation.disk.watermark.high.max_headroom=150gb");
    }

    #[test]
    fn explicit_watermarks_parse_and_validate() {
        let mut w = DiskWatermarks::default();
        for k in [LOW_KEY, HIGH_KEY, FLOOD_STAGE_KEY] {
            w.set(k, "1b").unwrap();
        }
        w.validate().unwrap();
        assert_eq!(w.low.free_bytes_threshold(100 * GB), 1);
        assert_eq!(w.high.describe(100 * GB), "cluster.routing.allocation.disk.watermark.high=1b");
        let mut w = DiskWatermarks::default();
        w.set(LOW_KEY, "0.5").unwrap();
        assert_eq!(w.low.watermark, Relative::Percent(50.0));
        // an explicit percentage has no headroom
        assert_eq!(w.low.describe(4000 * GB), "cluster.routing.allocation.disk.watermark.low=50%");
        w.set(HIGH_KEY, "40%").unwrap();
        assert_eq!(w.validate().unwrap_err(), "low disk watermark [50%] more than high disk watermark [40%]");
        w.set(HIGH_KEY, "1gb").unwrap();
        assert!(w.validate().unwrap_err().starts_with("unable to consistently parse"));
        assert_eq!(
            w.set(LOW_KEY, "x").unwrap_err(),
            "unable to parse [cluster.routing.allocation.disk.watermark.low=x] as either percentage or bytes"
        );
    }
}
