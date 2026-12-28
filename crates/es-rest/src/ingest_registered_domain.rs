// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   libs/web-utils/src/main/java/org/elasticsearch/web/RegisteredDomain.java
//   modules/ingest-common/src/main/java/org/elasticsearch/ingest/common/RegisteredDomainProcessor.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The registered_domain processor: a fully qualified domain name split
// into its domain, registered domain, effective top-level domain and
// subdomain by the public suffix list (public_suffix.rs).

use es_index::errors::EsException;

use crate::ingest::{read_boolean, read_string, ConfigMap};
use crate::ingest_doc::{string_node, IngestDoc};
use crate::ingest_parse::read_string_or;
use crate::ingest_pipeline::Kind;
use crate::public_suffix::default_matcher;

const TYPE: &str = "registered_domain";

/// RegisteredDomain.DomainInfo: the parts found, each set only when found.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct DomainInfo {
    pub(crate) domain: Option<String>,
    pub(crate) registered_domain: Option<String>,
    pub(crate) top_level_domain: Option<String>,
    pub(crate) subdomain: Option<String>,
}

/// RegisteredDomain.parseRegisteredDomainInfo: None when no information is
/// found (a blank name, one that is no public suffix and has no root with
/// a dot in it).
pub(crate) fn parse_registered_domain_info(fqdn: &str) -> Option<DomainInfo> {
    if fqdn.chars().all(crate::rest::java_is_whitespace) {
        return None;
    }
    let matcher = default_matcher();
    let Some(registered_domain) = matcher.domain_root(fqdn) else {
        if matcher.matches(fqdn) {
            return Some(DomainInfo {
                domain: Some(fqdn.to_string()),
                top_level_domain: Some(fqdn.to_string()),
                ..DomainInfo::default()
            });
        }
        return None;
    };
    // indexOf('.') + 1: 0 when there is no dot
    let index_of_dot = registered_domain.find('.').map_or(0, |i| i + 1);
    if index_of_dot > 0 && index_of_dot < registered_domain.len() {
        // the root is lowered (DnsUtils.normalize) and the name is not, so a
        // name with upper case letters has no subdomain
        let subdomain = fqdn
            .rfind(&format!(".{registered_domain}"))
            .filter(|&i| i > 0)
            .map(|i| fqdn[..i].to_string());
        return Some(DomainInfo {
            domain: Some(fqdn.to_string()),
            top_level_domain: Some(registered_domain[index_of_dot..].to_string()),
            registered_domain: Some(registered_domain),
            subdomain,
        });
    }
    None
}

#[derive(Debug)]
pub(crate) struct RegisteredDomainProcessor {
    field: String,
    target_field: String,
    ignore_missing: bool,
}

/// RegisteredDomainProcessor.Factory.create
pub(crate) fn create_registered_domain(tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
    let field = read_string(Some(TYPE), tag, config, "field")?;
    let target_field = read_string_or(TYPE, tag, config, "target_field", "")?;
    let ignore_missing = read_boolean(Some(TYPE), tag, config, "ignore_missing", true)?;
    Ok(Kind::RegisteredDomain(Box::new(RegisteredDomainProcessor { field, target_field, ignore_missing })))
}

impl RegisteredDomainProcessor {
    pub(crate) fn processor_type(&self) -> &'static str {
        TYPE
    }

    pub(crate) fn execute(&self, doc: &mut IngestDoc) -> Result<(), EsException> {
        let fqdn = doc.get_field_string(&self.field, self.ignore_missing)?;
        let prefix = if self.target_field.is_empty() { String::new() } else { format!("{}.", self.target_field) };
        let info = fqdn.as_deref().and_then(parse_registered_domain_info);
        let Some(info) = info else {
            if !self.ignore_missing {
                return Err(EsException::illegal_argument("unable to set domain information for document"));
            }
            return Ok(());
        };
        // the collector's calls, in the order parseRegisteredDomainInfo makes them
        let parts = [
            ("domain", &info.domain),
            ("registered_domain", &info.registered_domain),
            ("top_level_domain", &info.top_level_domain),
            ("subdomain", &info.subdomain),
        ];
        for (name, value) in parts {
            if let Some(value) = value {
                doc.set_field_value(&format!("{prefix}{name}"), string_node(value))?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(d: &str, r: Option<&str>, t: &str, s: Option<&str>) -> Option<DomainInfo> {
        Some(DomainInfo {
            domain: Some(d.into()),
            registered_domain: r.map(Into::into),
            top_level_domain: Some(t.into()),
            subdomain: s.map(Into::into),
        })
    }

    #[test]
    fn names_are_split_by_the_public_suffix_list() {
        let p = parse_registered_domain_info;
        assert_eq!(p("www.google.com"), info("www.google.com", Some("google.com"), "com", Some("www")));
        assert_eq!(p("example.com"), info("example.com", Some("example.com"), "com", None));
        assert_eq!(p("com"), info("com", None, "com", None));
        assert_eq!(
            p("www.books.amazon.co.uk"),
            info("www.books.amazon.co.uk", Some("amazon.co.uk"), "co.uk", Some("www.books"))
        );
        assert_eq!(p("foo.bar.baz"), None);
        assert_eq!(p(" \t"), None);
        assert_eq!(p(""), None);
        // the root is lowered, the name is not: no subdomain is found
        assert_eq!(p("WWW.Google.com"), info("WWW.Google.com", Some("google.com"), "com", None));
    }
}
