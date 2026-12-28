// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   TransportVersion.java (fromId, fromName, isCompatible, current,
//     minimumCompatible, minimumCCSVersion, isKnown, bestKnownVersion,
//     isPatchFrom, supports, toReleaseVersion, the VersionsHolder registry)
//   ReleaseVersions.java (generateVersionsLookup, lookupFunction, nextVersion)
//   Version.java (the release version of an id: major.minor.revision)
//
// The version of the wire protocol two nodes negotiate. The registry is
// the server's resource files (version_data.rs, generated): every
// definition's ids up to this branch's upper bound, the newest of which is
// the current version. A named version knows its patch versions, which
// back-port it to older release branches: `supports` accepts a wire
// version at or after the named one, or one in the same patch space
// (id / 1000) at or after one of its patch versions.
//
// JVM artifact: the record's nextPatchVersion linked list - replaced by the
// definition's id slice.

use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

use crate::version_data::{DEFINITIONS, MINIMUM_CCS_VERSION, MINIMUM_COMPATIBLE, RELEASES, UPPER_BOUND};

/// A transport version: its id, and for a registered one its definition
/// (name and ids) and its place among those ids.
#[derive(Debug, Clone, Copy)]
pub struct TransportVersion {
    id: i32,
    definition: Option<(Option<&'static str>, &'static [i32])>,
}

impl PartialEq for TransportVersion {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for TransportVersion {}

impl PartialOrd for TransportVersion {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for TransportVersion {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.id.cmp(&other.id)
    }
}

impl std::fmt::Display for TransportVersion {
    /// TransportVersion.toString: the id.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.id)
    }
}

struct Registry {
    by_id: HashMap<i32, (Option<&'static str>, &'static [i32])>,
    by_name: HashMap<&'static str, &'static [i32]>,
    sorted_ids: Vec<i32>,
    /// ReleaseVersions: the release versions of each id, the lowest and
    /// highest of them
    releases: BTreeMap<i32, (i32, i32)>,
}

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut by_id = HashMap::new();
        let mut by_name = HashMap::new();
        for &(name, ids) in DEFINITIONS {
            for &id in ids {
                by_id.insert(id, (name, ids));
            }
            if let Some(n) = name {
                by_name.insert(n, ids);
            }
        }
        let mut sorted_ids: Vec<i32> = by_id.keys().copied().collect();
        sorted_ids.sort_unstable();
        let current = *sorted_ids.last().expect("versions");
        let mut lists: BTreeMap<i32, Vec<i32>> = BTreeMap::new();
        // Version.CURRENT for the current id, then each line of the file
        lists.entry(current).or_default().push(release_id(crate::RELEASE_VERSION));
        for &(release, id) in RELEASES {
            lists.entry(id).or_default().push(release_id(release));
        }
        let releases = lists
            .into_iter()
            .map(|(id, mut v)| {
                v.sort_unstable();
                (id, (v[0], v[v.len() - 1]))
            })
            .collect();
        Registry { by_id, by_name, sorted_ids, releases }
    })
}

/// Version.fromString of `major.minor.revision`: the id with build 99.
fn release_id(release: &str) -> i32 {
    let parts: Vec<i32> = release.split('.').map(|p| p.parse().expect("a release number")).collect();
    parts[0] * 1_000_000 + parts[1] * 10_000 + parts[2] * 100 + 99
}

/// Version.toString of an id: major.minor.revision.
fn release_string(id: i32) -> String {
    format!("{}.{}.{}", (id / 1_000_000) % 100, (id / 10_000) % 100, (id / 100) % 100)
}

impl TransportVersion {
    /// TransportVersion.fromId: the registered version, or a placeholder.
    pub fn from_id(id: i32) -> TransportVersion {
        TransportVersion { id, definition: registry().by_id.get(&id).copied() }
    }

    /// TransportVersion.fromName: the newest id of a referable definition.
    /// Panics on a name the registry does not hold, as the server fails
    /// to start when code names an undefined version.
    pub fn from_name(name: &str) -> TransportVersion {
        let ids = registry()
            .by_name
            .get(name)
            .unwrap_or_else(|| panic!("Unknown transport version [{name}]"));
        Self::from_id(ids[0])
    }

    pub fn id(&self) -> i32 {
        self.id
    }

    pub fn name(&self) -> Option<&'static str> {
        self.definition.and_then(|(n, _)| n)
    }

    /// TransportVersion.current: the newest registered version.
    pub fn current() -> TransportVersion {
        Self::from_id(*registry().sorted_ids.last().expect("versions"))
    }

    pub fn zero() -> TransportVersion {
        TransportVersion { id: 0, definition: None }
    }

    pub fn minimum_compatible() -> TransportVersion {
        Self::from_id(MINIMUM_COMPATIBLE)
    }

    pub fn minimum_ccs_version() -> TransportVersion {
        Self::from_id(MINIMUM_CCS_VERSION)
    }

    /// isCompatible: at or after the minimum compatible version.
    pub fn is_compatible(version: TransportVersion) -> bool {
        version.id >= MINIMUM_COMPATIBLE
    }

    pub fn is_known(&self) -> bool {
        self.definition.is_some()
    }

    /// bestKnownVersion: itself when registered, else the newest
    /// registered version older than it (zero when there is none).
    pub fn best_known_version(&self) -> TransportVersion {
        if self.is_known() {
            return *self;
        }
        let ids = &registry().sorted_ids;
        match ids.partition_point(|&i| i < self.id) {
            0 => Self::zero(),
            n => Self::from_id(ids[n - 1]),
        }
    }

    /// isPatchFrom: in the same patch space (id / 1000), at or after it.
    pub fn is_patch_from(&self, version: TransportVersion) -> bool {
        self.id >= version.id && self.id / 1000 == version.id / 1000
    }

    /// supports: at or after `version`, or a patch from one of its patch
    /// versions (the ids of its definition after its own).
    pub fn supports(&self, version: TransportVersion) -> bool {
        if self.id >= version.id {
            return true;
        }
        let Some((_, ids)) = version.definition else { return false };
        let at = ids.iter().position(|&i| i == version.id).expect("the definition holds its id");
        ids[at + 1..].iter().any(|&p| self.is_patch_from(TransportVersion::from_id(p)))
    }

    pub fn min(a: TransportVersion, b: TransportVersion) -> TransportVersion {
        if a.id < b.id {
            a
        } else {
            b
        }
    }

    /// toReleaseVersion: the release, or range of releases, whose
    /// transport version this is, from TransportVersions.csv.
    pub fn to_release_version(&self) -> String {
        let releases = &registry().releases;
        let id = self.id;
        let (lower, upper) = match releases.get(&id) {
            Some(&(lo, hi)) => (release_string(lo), release_string(hi)),
            None => {
                let Some((_, &(_, below_hi))) = releases.range(..id).next_back() else {
                    return release_string(id);
                };
                // nextVersion: one revision past the release below
                let lower = release_string(below_hi + 100);
                let upper = match releases.range(id + 1..).next() {
                    Some((_, &(above_lo, _))) => release_string(above_lo),
                    None => format!("[{id}]"),
                };
                (lower, upper)
            }
        };
        if lower == upper {
            lower
        } else {
            format!("{lower}-{upper}")
        }
    }
}

/// The current version is the branch's upper bound.
const _: () = assert!(UPPER_BOUND > MINIMUM_COMPATIBLE);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_registry_is_this_release_s() {
        assert_eq!(TransportVersion::current().id(), 9_610_006);
        assert_eq!(TransportVersion::current().id(), UPPER_BOUND);
        assert_eq!(TransportVersion::current().to_release_version(), "9.6.0");
        assert!(TransportVersion::is_compatible(TransportVersion::from_id(8_841_000)));
        assert!(!TransportVersion::is_compatible(TransportVersion::from_id(8_840_999)));
    }

    #[test]
    fn unknown_versions_fall_back_to_the_newest_older_known_one() {
        let v = TransportVersion::from_id(9_999_999);
        assert!(!v.is_known());
        assert_eq!(v.best_known_version(), TransportVersion::current());
        assert_eq!(TransportVersion::from_id(1).best_known_version(), TransportVersion::zero());
    }

    #[test]
    fn named_versions_support_their_patches() {
        // a definition with patch versions: a wire version in a patch's
        // space at or after it supports the named version
        let (name, ids) = DEFINITIONS.iter().find(|(n, ids)| n.is_some() && ids.len() > 1).copied().unwrap();
        let v = TransportVersion::from_name(name.unwrap());
        assert_eq!(v.id(), ids[0]);
        let patch = ids[1];
        assert!(TransportVersion::from_id(patch).supports(v));
        assert!(TransportVersion::from_id(patch + 1).supports(v) || (patch + 1) / 1000 != patch / 1000);
        assert!(!TransportVersion::from_id(patch - 1).supports(v) || TransportVersion::from_id(patch - 1).id() >= v.id());
    }

    #[test]
    fn release_versions_name_the_releases_of_an_id() {
        let (release, id) = RELEASES[RELEASES.len() - 1];
        assert!(TransportVersion::from_id(id).to_release_version().contains(release));
        assert_eq!(TransportVersion::from_id(7_000_099).to_release_version(), "7.0.0");
        assert_eq!(TransportVersion::from_id(6_080_099).to_release_version(), "6.8.0");
    }
}
