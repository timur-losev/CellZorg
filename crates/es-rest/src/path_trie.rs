// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/common/path/PathTrie.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The route trie of RestController: a path is split on `/` (Java
// String.split: trailing empty tokens dropped), each token selects an
// explicit child or the wildcard child (`{name}` at insertion), and a
// lookup runs in one of four matching modes that decide where a wildcard
// may stand in for an explicit token. Path parameters are not recorded
// here: the router binds them from the matched route's own pattern (see
// router.rs); a lookup only hands each token a wildcard stands for to the
// caller, which decodes it as recordWildcardParam does (a failure ends the
// lookup). JVM artifacts not carried over: the copy-on-write children
// maps and synchronized inserts (the trie is built once, then read only).

use std::collections::HashMap;

const WILDCARD: &str = "*";

/// PathTrie.TrieMatchingMode, in the order RestController tries them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrieMatchingMode {
    /// explicitly mapped nodes only, no wildcards
    ExplicitNodesOnly,
    /// explicitly mapped nodes, with wildcards allowed as root nodes
    WildcardRootNodesAllowed,
    /// explicitly mapped nodes, with wildcards allowed as leaf nodes
    WildcardLeafNodesAllowed,
    /// explicit and wildcard nodes
    WildcardNodesAllowed,
}

pub const ALL_MODES: [TrieMatchingMode; 4] = [
    TrieMatchingMode::ExplicitNodesOnly,
    TrieMatchingMode::WildcardRootNodesAllowed,
    TrieMatchingMode::WildcardLeafNodesAllowed,
    TrieMatchingMode::WildcardNodesAllowed,
];

fn is_named_wildcard(key: &str) -> bool {
    key.starts_with('{') && key.ends_with('}')
}

/// Java's `path.split("/")`: trailing empty tokens are removed
fn java_split(path: &str) -> Vec<&str> {
    let mut v: Vec<&str> = path.split('/').collect();
    while v.last() == Some(&"") {
        v.pop();
    }
    v
}

struct TrieNode<T> {
    value: Option<T>,
    named_wildcard: Option<String>,
    children: HashMap<String, TrieNode<T>>,
}

impl<T> TrieNode<T> {
    fn new(key: &str, value: Option<T>) -> Self {
        let named_wildcard = is_named_wildcard(key).then(|| key[1..key.len() - 1].to_string());
        TrieNode { value, named_wildcard, children: HashMap::new() }
    }

    fn update_named_wildcard(&mut self, key: &str) -> Result<(), String> {
        let new_name = &key[1..key.len() - 1];
        match &self.named_wildcard {
            Some(name) if name != new_name => {
                Err(format!("Trying to use conflicting wildcard names for same path: {name} and {new_name}"))
            }
            _ => {
                self.named_wildcard = Some(new_name.to_string());
                Ok(())
            }
        }
    }

    fn insert_or_update(&mut self, path: &[&str], index: usize, value: T, updater: &dyn Fn(&mut T, T)) -> Result<(), String> {
        if index >= path.len() {
            return Ok(());
        }
        let token = path[index];
        let key = if is_named_wildcard(token) { WILDCARD } else { token };
        let last = index == path.len() - 1;
        if !self.children.contains_key(key) {
            let node = TrieNode::new(token, None);
            self.children.insert(key.to_string(), node);
        } else if is_named_wildcard(token) {
            self.children.get_mut(key).expect("present").update_named_wildcard(token)?;
        }
        let node = self.children.get_mut(key).expect("present");
        if last {
            match node.value.as_mut() {
                Some(old) => updater(old, value),
                None => node.value = Some(value),
            }
            return Ok(());
        }
        node.insert_or_update(path, index + 1, value, updater)
    }

    /// `wildcard` sees each token bound to a wildcard on the way
    /// (recordWildcardParam, whose decoding may fail and end the lookup).
    fn retrieve<E>(
        &self,
        path: &[&str],
        index: usize,
        mode: TrieMatchingMode,
        wildcard: &mut dyn FnMut(&str) -> Result<(), E>,
    ) -> Result<Option<&T>, E> {
        use TrieMatchingMode::*;
        if index >= path.len() {
            return Ok(None);
        }
        let token = path[index];
        let used_wildcard;
        let node = match self.children.get(token) {
            None => {
                let allowed = match mode {
                    WildcardNodesAllowed => true,
                    // allow root node wildcard matches
                    WildcardRootNodesAllowed => index == 1,
                    // allow leaf node wildcard matches
                    WildcardLeafNodesAllowed => index + 1 == path.len(),
                    ExplicitNodesOnly => false,
                };
                if !allowed {
                    return Ok(None);
                }
                used_wildcard = true;
                match self.children.get(WILDCARD) {
                    Some(w) => w,
                    None => return Ok(None),
                }
            }
            Some(explicit) => {
                let wildcard = self.children.get(WILDCARD);
                if index + 1 == path.len()
                    && explicit.value.is_none()
                    && !matches!(mode, ExplicitNodesOnly | WildcardRootNodesAllowed)
                    && wildcard.is_some()
                {
                    // at the end of the path, the explicit node has no value
                    // but there is a wildcard child: use it
                    used_wildcard = true;
                    wildcard.expect("checked")
                } else if index == 1 && explicit.value.is_none() && mode == WildcardRootNodesAllowed && wildcard.is_some() {
                    // at the root, and root wildcards are allowed
                    used_wildcard = true;
                    wildcard.expect("checked")
                } else {
                    used_wildcard = token == WILDCARD;
                    explicit
                }
            }
        };
        // recordWildcardParam: every wildcard of RestController's trie is
        // named (here the names are not kept: see router.rs)
        if self.children.get(WILDCARD).is_some_and(|w| std::ptr::eq(w, node)) {
            wildcard(token)?;
        }
        if index == path.len() - 1 {
            return Ok(node.value.as_ref());
        }
        let mut found = node.retrieve(path, index + 1, mode, wildcard)?;
        if found.is_none() && !used_wildcard && mode != ExplicitNodesOnly {
            if let Some(w) = self.children.get(WILDCARD) {
                wildcard(token)?;
                found = w.retrieve(path, index + 1, mode, wildcard)?;
            }
        }
        Ok(found)
    }
}

pub struct PathTrie<T> {
    root: TrieNode<T>,
    root_value: Option<T>,
}

impl<T> Default for PathTrie<T> {
    fn default() -> Self {
        PathTrie { root: TrieNode::new("/", None), root_value: None }
    }
}

impl<T> PathTrie<T> {
    /// PathTrie.insertOrUpdate: a value already at the path is combined
    /// with the new one by `updater`.
    pub fn insert_or_update(&mut self, path: &str, value: T, updater: &dyn Fn(&mut T, T)) -> Result<(), String> {
        let tokens = java_split(path);
        if tokens.is_empty() {
            match self.root_value.as_mut() {
                Some(old) => updater(old, value),
                None => self.root_value = Some(value),
            }
            return Ok(());
        }
        // supports initial delimiter
        let index = usize::from(tokens[0].is_empty());
        self.root.insert_or_update(&tokens, index, value, updater)
    }

    pub fn retrieve(&self, path: &str, mode: TrieMatchingMode) -> Option<&T> {
        let ok: Result<_, ()> = self.retrieve_with(path, mode, &mut |_| Ok(()));
        ok.ok().flatten()
    }

    /// PathTrie.retrieve with a parameter map: each token a wildcard
    /// stands for passes through `wildcard` (RestController decodes it, and
    /// a failure ends the lookup).
    pub fn retrieve_with<E>(
        &self,
        path: &str,
        mode: TrieMatchingMode,
        wildcard: &mut dyn FnMut(&str) -> Result<(), E>,
    ) -> Result<Option<&T>, E> {
        if path.is_empty() {
            return Ok(self.root_value.as_ref());
        }
        let tokens = java_split(path);
        if tokens.is_empty() {
            return Ok(self.root_value.as_ref());
        }
        let index = usize::from(tokens[0].is_empty());
        self.root.retrieve(&tokens, index, mode, wildcard)
    }

    /// PathTrie.retrieveAll: one lookup per matching mode, in order
    pub fn retrieve_all<'a>(&'a self, path: &'a str) -> impl Iterator<Item = Option<&'a T>> + 'a {
        ALL_MODES.into_iter().map(move |m| self.retrieve(path, m))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trie(paths: &[&str]) -> PathTrie<String> {
        let mut t = PathTrie::default();
        for p in paths {
            t.insert_or_update(p, p.to_string(), &|_, _| panic!("duplicate")).unwrap();
        }
        t
    }

    // PathTrieTests (testPath, testEmptyPath, testDifferentNamesOnDifferentPath,
    // testSameNameOnDifferentPath, testPreferNonWildcardExecution,
    // testWildcardMatchingModes, testExplicitMatchingMode, testSamePathConcreteResolution)
    #[test]
    fn matches_like_elasticsearch() {
        let t = trie(&["/a/b/c", "/a/b", "/a/{type}/{id}", "/x/{type}/z", "/{index}/insert/{name}", "/{index}/{type}"]);
        let get = |p: &str| t.retrieve(p, TrieMatchingMode::WildcardNodesAllowed).cloned();
        assert_eq!(get("/a/b/c").as_deref(), Some("/a/b/c"));
        assert_eq!(get("/a/b").as_deref(), Some("/a/b"));
        assert_eq!(get("/a/x/y").as_deref(), Some("/a/{type}/{id}"));
        assert_eq!(get("/x/q/z").as_deref(), Some("/x/{type}/z"));
        assert_eq!(get("/i/insert/n").as_deref(), Some("/{index}/insert/{name}"));
        // the explicit `a` branch matches through its wildcards first
        assert_eq!(get("/a/insert/n").as_deref(), Some("/a/{type}/{id}"));
        // the explicit `x` branch fails at `y`, then the root wildcard is
        // tried (backtracking) and fails too
        assert_eq!(get("/x/q/y").as_deref(), None);
        assert_eq!(get("/q").as_deref(), None);
        assert_eq!(get("/q/w").as_deref(), Some("/{index}/{type}"));

        let t = trie(&["{index}/{type}/{id}", "{index}/{type}/_create", "/_cat/indices"]);
        let mode = |p: &str, m| t.retrieve(p, m).cloned();
        use TrieMatchingMode::*;
        assert_eq!(mode("/index/type/_create", ExplicitNodesOnly), None);
        // only the first token may be a wildcard in this mode
        assert_eq!(mode("/index/type/_create", WildcardRootNodesAllowed), None);
        assert_eq!(mode("/index/type/_create", WildcardNodesAllowed).as_deref(), Some("{index}/{type}/_create"));
        assert_eq!(mode("/index/type/id", WildcardRootNodesAllowed), None);
        assert_eq!(mode("/index/type/id", WildcardNodesAllowed).as_deref(), Some("{index}/{type}/{id}"));
        assert_eq!(mode("/_cat/indices", ExplicitNodesOnly).as_deref(), Some("/_cat/indices"));
        assert_eq!(mode("/_cat/x", WildcardLeafNodesAllowed), None);

        // an explicit branch that dead-ends falls back to the wildcard
        let t = trie(&["/a/b/c", "/{index}/b/d"]);
        assert_eq!(t.retrieve("/a/b/d", WildcardNodesAllowed).map(String::as_str), Some("/{index}/b/d"));
        assert_eq!(t.retrieve("/a/b/d", ExplicitNodesOnly), None);
    }

    #[test]
    fn root_and_trailing_slashes() {
        let t = trie(&["/", "/a"]);
        assert_eq!(t.retrieve("/", TrieMatchingMode::ExplicitNodesOnly).map(String::as_str), Some("/"));
        assert_eq!(t.retrieve("", TrieMatchingMode::ExplicitNodesOnly).map(String::as_str), Some("/"));
        assert_eq!(t.retrieve("/a/", TrieMatchingMode::ExplicitNodesOnly).map(String::as_str), Some("/a"));
        assert_eq!(t.retrieve("//a", TrieMatchingMode::WildcardNodesAllowed), None);
    }

    #[test]
    fn conflicting_wildcard_names_are_refused() {
        let mut t = PathTrie::default();
        t.insert_or_update("/{index}/a", 1, &|_, _| {}).unwrap();
        let e = t.insert_or_update("/{alias}/b", 2, &|_, _| {}).unwrap_err();
        assert_eq!(e, "Trying to use conflicting wildcard names for same path: index and alias");
    }
}
