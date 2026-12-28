// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: org.apache.httpcomponents:httpclient:4.5.14 (the version Elasticsearch 9.6.0 bundles),
//   httpclient-4.5.14-sources.jar: org/apache/http/conn/util/{PublicSuffixMatcher,PublicSuffixListParser,
//   PublicSuffixMatcherLoader,PublicSuffixList,DomainType,DnsUtils}.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// The public suffix matcher that Elasticsearch's RegisteredDomain reads
// domains with: PublicSuffixMatcherLoader.getDefault, the Mozilla Public
// Suffix List bundled in the same jar (resources/public-suffix, MPL-2.0),
// parsed by type into its ICANN and PRIVATE sections, and
// PublicSuffixMatcher.getDomainRoot and matches without an expected type.
//
// JVM artifact: the loader's double-checked lazy singleton and the
// matcher's ConcurrentHashMaps are a OnceLock over two plain HashMaps; the
// rules are only read once built.

use std::collections::HashMap;
use std::sync::OnceLock;

const LIST: &str = include_str!("../resources/public-suffix/public-suffix-list.txt");

/// DomainType: UNKNOWN never occurs in the lists parsed by type.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum DomainType {
    Icann,
    Private,
}

pub(crate) struct PublicSuffixMatcher {
    rules: HashMap<String, DomainType>,
    exceptions: HashMap<String, DomainType>,
}

/// PublicSuffixMatcherLoader.getDefault: the bundled list.
pub(crate) fn default_matcher() -> &'static PublicSuffixMatcher {
    static MATCHER: OnceLock<PublicSuffixMatcher> = OnceLock::new();
    MATCHER.get_or_init(|| PublicSuffixMatcher::from_lists(parse_by_type(LIST)))
}

/// A parsed section of the list: PublicSuffixList.
struct SuffixList {
    domain_type: DomainType,
    rules: Vec<String>,
    exceptions: Vec<String>,
}

/// BufferedReader.readLine: lines end at \n, \r or \r\n.
fn read_lines(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        match rest.find(['\n', '\r']) {
            None => {
                let line = rest;
                rest = "";
                Some(line)
            }
            Some(i) => {
                let line = &rest[..i];
                let skip = if rest[i..].starts_with("\r\n") { 2 } else { 1 };
                rest = &rest[i + skip..];
                Some(line)
            }
        }
    })
}

/// PublicSuffixListParser.parseByType: the rules between the BEGIN and END
/// markers of the ICANN and PRIVATE sections; a section without rules is
/// left out.
fn parse_by_type(text: &str) -> Vec<SuffixList> {
    let mut result = Vec::with_capacity(2);
    let mut domain_type: Option<DomainType> = None;
    let mut rules: Option<Vec<String>> = None;
    let mut exceptions: Option<Vec<String>> = None;
    for line in read_lines(text) {
        if line.is_empty() {
            continue;
        }
        if line.starts_with("//") {
            match domain_type {
                None => {
                    if line.contains("===BEGIN ICANN DOMAINS===") {
                        domain_type = Some(DomainType::Icann);
                    } else if line.contains("===BEGIN PRIVATE DOMAINS===") {
                        domain_type = Some(DomainType::Private);
                    }
                }
                Some(t) => {
                    if line.contains("===END ICANN DOMAINS===") || line.contains("===END PRIVATE DOMAINS===") {
                        if let Some(r) = rules.take() {
                            result.push(SuffixList { domain_type: t, rules: r, exceptions: exceptions.take().unwrap_or_default() });
                        }
                        domain_type = None;
                        exceptions = None;
                    }
                }
            }
            continue;
        }
        if domain_type.is_none() {
            continue;
        }
        // a leading dot is optional
        let line = line.strip_prefix('.').unwrap_or(line);
        // an exclamation mark marks an exception to a wildcard rule
        match line.strip_prefix('!') {
            Some(exception) => exceptions.get_or_insert_with(Vec::new).push(exception.to_string()),
            None => rules.get_or_insert_with(Vec::new).push(line.to_string()),
        }
    }
    result
}

/// DnsUtils.normalize: ASCII upper case letters lowered, nothing else.
pub(crate) fn normalize(s: &str) -> String {
    s.chars().map(|c| c.to_ascii_lowercase()).collect()
}

impl PublicSuffixMatcher {
    /// PublicSuffixMatcher(Collection<PublicSuffixList>): a later list's
    /// rule replaces an earlier one's type.
    fn from_lists(lists: Vec<SuffixList>) -> PublicSuffixMatcher {
        let mut rules = HashMap::new();
        let mut exceptions = HashMap::new();
        for list in lists {
            for rule in list.rules {
                rules.insert(rule, list.domain_type);
            }
            for exception in list.exceptions {
                exceptions.insert(exception, list.domain_type);
            }
        }
        PublicSuffixMatcher { rules, exceptions }
    }

    /// getDomainRoot(domain, null): the registrable domain, None for a
    /// public suffix (or a name starting with a dot).
    pub(crate) fn domain_root(&self, domain: &str) -> Option<String> {
        if domain.starts_with('.') {
            return None;
        }
        let normalized = normalize(domain);
        let mut segment: Option<&str> = Some(&normalized);
        let mut result: Option<&str> = None;
        while let Some(seg) = segment {
            // an exception rule takes priority over any other matching rule
            let key = cr_java_net::idn::to_unicode(seg);
            if self.exceptions.contains_key(key.as_ref()) {
                return Some(seg.to_string());
            }
            if let Some(&rule) = self.rules.get(key.as_ref()) {
                if rule == DomainType::Private {
                    return Some(seg.to_string());
                }
                return result.map(str::to_string);
            }
            let next = seg.find('.').map(|dot| &seg[dot + 1..]);
            if let Some(next) = next {
                let wildcard = format!("*.{}", cr_java_net::idn::to_unicode(next));
                if let Some(&rule) = self.rules.get(&wildcard) {
                    if rule == DomainType::Private {
                        return Some(seg.to_string());
                    }
                    return result.map(str::to_string);
                }
            }
            result = Some(seg);
            segment = next;
        }
        result.map(str::to_string)
    }

    /// matches(domain, null): the domain, less one leading dot, is a public
    /// suffix.
    pub(crate) fn matches(&self, domain: &str) -> bool {
        self.domain_root(domain.strip_prefix('.').unwrap_or(domain)).is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundled_list_is_read_by_section() {
        let lists = parse_by_type(LIST);
        assert_eq!(lists.len(), 2);
        assert_eq!(lists[0].domain_type, DomainType::Icann);
        assert_eq!(lists[1].domain_type, DomainType::Private);
        assert!(lists[0].rules.iter().any(|r| r == "co.uk"));
        assert!(lists.iter().flat_map(|l| &l.exceptions).any(|e| e == "www.ck"));
    }

    #[test]
    fn domain_roots_follow_the_rules() {
        let m = default_matcher();
        assert_eq!(m.domain_root("www.google.com").as_deref(), Some("google.com"));
        assert_eq!(m.domain_root("WWW.Books.Amazon.CO.UK").as_deref(), Some("amazon.co.uk"));
        assert_eq!(m.domain_root("com"), None);
        assert!(m.matches("com"));
        assert!(m.matches(".co.uk"));
        assert_eq!(m.domain_root(".example.com"), None);
        // foo.bar.baz: no rule matches, so the last segment is the root
        assert_eq!(m.domain_root("foo.bar.baz").as_deref(), Some("baz"));
        // the wildcard rule *.ck and its exception !www.ck
        assert_eq!(m.domain_root("a.b.ck").as_deref(), Some("a.b.ck"));
        assert_eq!(m.domain_root("www.ck").as_deref(), Some("www.ck"));
        // a PRIVATE rule is itself the root
        assert_eq!(m.domain_root("blogspot.com").as_deref(), Some("blogspot.com"));
        // unicode rules looked up through IDN.toUnicode
        assert_eq!(m.domain_root("shop.xn--55qx5d.cn").as_deref(), Some("shop.xn--55qx5d.cn"));
        assert_eq!(m.domain_root("a.shop.公司.cn").as_deref(), Some("shop.公司.cn"));
    }
}
