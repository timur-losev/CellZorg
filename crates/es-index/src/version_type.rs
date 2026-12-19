// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/VersionType.java
//   server/src/main/java/org/elasticsearch/common/lucene/uid/Versions.java (the sentinels)
//
// How a write or a read with a version compares it with the document's
// current version: INTERNAL versions are the engine's own (a write may only
// expect "any" or "deleted"; it bumps the version by one), EXTERNAL and
// EXTERNAL_GTE take the version the request carries as the document's new
// version when it is higher (or higher or equal) than the current one, so
// a deleted document's version still guards against an older write.

use crate::errors::EsException;

/// Versions.MATCH_ANY: no version expected.
pub const MATCH_ANY: i64 = -3;
/// Versions.MATCH_DELETED: the document is expected to be missing or deleted.
pub const MATCH_DELETED: i64 = -4;
/// Versions.NOT_FOUND: there is no current version.
pub const NOT_FOUND: i64 = -1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionType {
    Internal,
    External,
    ExternalGte,
}

impl VersionType {
    /// VersionType.fromString
    pub fn from_string(s: &str) -> Result<VersionType, EsException> {
        match s {
            "internal" => Ok(VersionType::Internal),
            "external" | "external_gt" => Ok(VersionType::External),
            "external_gte" => Ok(VersionType::ExternalGte),
            _ => Err(EsException::illegal_argument(format!("No version type match [{s}]"))),
        }
    }

    /// The enum constant's name (Enum.name / toString)
    pub fn name(self) -> &'static str {
        match self {
            VersionType::Internal => "INTERNAL",
            VersionType::External => "EXTERNAL",
            VersionType::ExternalGte => "EXTERNAL_GTE",
        }
    }

    /// VersionType.isVersionConflictForWrites
    pub fn is_version_conflict_for_writes(self, current: i64, expected: i64, deleted: bool) -> bool {
        match self {
            VersionType::Internal => internal_conflict(current, expected, deleted),
            VersionType::External => current != NOT_FOUND && (expected == MATCH_ANY || current >= expected),
            VersionType::ExternalGte => current != NOT_FOUND && (expected == MATCH_ANY || current > expected),
        }
    }

    /// VersionType.explainConflictForWrites
    pub fn explain_conflict_for_writes(self, current: i64, expected: i64) -> String {
        match self {
            VersionType::Internal if expected == MATCH_DELETED => {
                format!("document already exists (current version [{current}])")
            }
            VersionType::Internal if current == NOT_FOUND => {
                format!("document does not exist (expected version [{expected}])")
            }
            VersionType::Internal => {
                format!("current version [{current}] is different than the one provided [{expected}]")
            }
            VersionType::External => {
                format!("current version [{current}] is higher or equal to the one provided [{expected}]")
            }
            VersionType::ExternalGte => format!("current version [{current}] is higher than the one provided [{expected}]"),
        }
    }

    /// VersionType.isVersionConflictForReads
    pub fn is_version_conflict_for_reads(self, current: i64, expected: i64) -> bool {
        match self {
            VersionType::Internal => internal_conflict(current, expected, false),
            _ => expected != MATCH_ANY && (current == NOT_FOUND || current != expected),
        }
    }

    /// VersionType.explainConflictForReads (the three types agree)
    pub fn explain_conflict_for_reads(self, current: i64, expected: i64) -> String {
        if current == NOT_FOUND {
            format!("document does not exist (expected version [{expected}])")
        } else {
            format!("current version [{current}] is different than the one provided [{expected}]")
        }
    }

    /// VersionType.updateVersion: the version a write gives the document
    pub fn update_version(self, current: i64, expected: i64) -> i64 {
        match self {
            VersionType::Internal if current == NOT_FOUND => 1,
            VersionType::Internal => current + 1,
            _ => expected,
        }
    }

    /// VersionType.validateVersionForWrites
    pub fn validate_version_for_writes(self, version: i64) -> bool {
        match self {
            VersionType::Internal => version > 0 || version == MATCH_ANY || version == MATCH_DELETED,
            _ => version >= 0,
        }
    }

    /// VersionType.validateVersionForReads (NOT_FOUND is no valid input)
    pub fn validate_version_for_reads(self, version: i64) -> bool {
        match self {
            VersionType::Internal => version > 0 || version == MATCH_ANY,
            _ => version >= 0 || version == MATCH_ANY,
        }
    }
}

/// INTERNAL's isVersionConflict
fn internal_conflict(current: i64, expected: i64, deleted: bool) -> bool {
    match expected {
        MATCH_ANY => false,
        MATCH_DELETED => !deleted,
        _ => current != expected,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_types_guard_with_the_current_version_even_when_deleted() {
        let (e, g) = (VersionType::External, VersionType::ExternalGte);
        assert!(!e.is_version_conflict_for_writes(NOT_FOUND, 0, true));
        assert!(e.is_version_conflict_for_writes(5, 5, false));
        assert!(!e.is_version_conflict_for_writes(5, 6, true));
        assert!(e.is_version_conflict_for_writes(5, MATCH_ANY, false));
        assert!(!g.is_version_conflict_for_writes(6, 6, true));
        assert!(g.is_version_conflict_for_writes(6, 4, false));
        assert_eq!(e.update_version(5, 6), 6);
        assert_eq!(VersionType::Internal.update_version(NOT_FOUND, MATCH_ANY), 1);
        assert_eq!(VersionType::Internal.update_version(3, MATCH_ANY), 4);
        assert!(VersionType::Internal.is_version_conflict_for_writes(3, MATCH_DELETED, false));
        assert!(!VersionType::Internal.is_version_conflict_for_writes(3, MATCH_DELETED, true));
        assert_eq!(e.explain_conflict_for_writes(5, 5), "current version [5] is higher or equal to the one provided [5]");
        assert_eq!(
            VersionType::Internal.explain_conflict_for_writes(2, MATCH_DELETED),
            "document already exists (current version [2])"
        );
        assert!(g.is_version_conflict_for_reads(NOT_FOUND, 1));
        assert!(!g.is_version_conflict_for_reads(NOT_FOUND, MATCH_ANY));
    }
}
