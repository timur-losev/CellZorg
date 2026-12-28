// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/env/Environment.java (the
//     node's directories: path.home, the config directory, path.data,
//     path.repo, the logs, lib, modules and plugins directories)
//   server/src/main/java/org/elasticsearch/index/analysis/Analysis.java
//     (getWordList, loadWordList, getReaderFromFile, isNotEntitled)
//   libs/entitlement/src/main/java/org/elasticsearch/entitlement/bootstrap/HardcodedEntitlements.java
//     (createServerEntitlements: the files the server reads)
//   libs/entitlement/src/main/java/org/elasticsearch/entitlement/runtime/policy/PolicyManager.java
//     (createForbiddenPaths)
//   libs/entitlement/src/main/java/org/elasticsearch/entitlement/runtime/policy/FileAccessTree.java
//     (normalizePath, canRead, checkPath)
//   libs/entitlement/src/main/java/org/elasticsearch/entitlement/runtime/policy/{FileAccessTreeComparison,
//     CaseSensitiveComparison,CaseInsensitiveComparison}.java (isParent)
//
// The node's directories, and the files of the config directory that
// analysis settings name (`stopwords_path`, `synonyms_path` and the other
// `*_path` settings): a path is resolved against the config directory
// (an absolute one stands as it is) and read when the server's file
// entitlements let it - below the config, plugins, modules, lib, logs,
// data and repository directories (and a few Linux system files), never
// elasticsearch.yml, jvm.options or jvm.options.d of the config directory.
// Elasticsearch checks the entitlement when the file is opened, by the
// normalized absolute path, and names the path in its errors as it was
// resolved. JVM artifact: the sorted arrays FileAccessTree binary-searches
// (its readable directories pruned of those below others) answer whether a
// readable directory holds the path; here every one is asked. The JVM's
// temp directory and the JDK's conf directory, which every component may
// read in Elasticsearch, have no counterpart on this node (D-0128).

use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use crate::analysis::AnalysisError;

/// The node's directories (Environment), absolute and normalized.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Environment {
    home: PathBuf,
    config: PathBuf,
    data: Vec<PathBuf>,
    repo: Vec<PathBuf>,
}

static ENVIRONMENT: OnceLock<Environment> = OnceLock::new();

/// The environment of this process's node, from its start.
pub fn install(env: Environment) {
    let _ = ENVIRONMENT.set(env);
}

/// The node's environment, when it was given a home (path.home) or a
/// config directory.
pub fn installed() -> Option<&'static Environment> {
    ENVIRONMENT.get()
}

/// PathUtils.get(path).toAbsolutePath().normalize(): lexically, without
/// following links.
pub fn absolute_normalized(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut out = PathBuf::new();
    for c in absolute.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                // the root has no parent: it stays
                if !matches!(out.components().next_back(), Some(Component::RootDir | Component::Prefix(_)) | None) {
                    out.pop();
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

impl Environment {
    /// Environment's constructor: the home (path.home), the config
    /// directory (the launcher's ES_PATH_CONF, else `<home>/config`), the
    /// data and repository roots.
    pub fn new(home: &Path, config: Option<&Path>, data: &[PathBuf], repo: &[PathBuf]) -> Environment {
        let home = absolute_normalized(home);
        let config = match config {
            Some(c) => absolute_normalized(c),
            None => home.join("config"),
        };
        Environment {
            config,
            data: data.iter().map(|d| absolute_normalized(d)).collect(),
            repo: repo.iter().map(|d| absolute_normalized(d)).collect(),
            home,
        }
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn config_dir(&self) -> &Path {
        &self.config
    }

    /// The logs directory: path.logs is not a setting of this node, so
    /// Environment's default, `<home>/logs`.
    pub fn logs_dir(&self) -> PathBuf {
        self.home.join("logs")
    }

    /// HardcodedEntitlements.createServerEntitlements: the directories and
    /// files the server reads (READ or READ_WRITE)
    fn readable(&self) -> Vec<PathBuf> {
        let mut out = vec![
            self.home.join("plugins"),
            self.home.join("modules"),
            self.config.clone(),
            self.logs_dir(),
            self.home.join("lib"),
        ];
        out.extend(self.data.iter().cloned());
        out.extend(self.repo.iter().cloned());
        if cfg!(target_os = "linux") {
            for f in [
                "/etc/os-release",
                "/etc/system-release",
                "/usr/lib/os-release",
                "/proc/sys/vm/max_map_count",
                "/proc/meminfo",
                "/proc/loadavg",
                "/proc/self/cgroup",
                "/sys/fs/cgroup/",
                "/proc/self/mountinfo",
                "/proc/diskstats",
            ] {
                out.push(PathBuf::from(f));
            }
        }
        // FileAccessTree's addPathAndMaybeLink: a path that exists is also
        // readable at its real path, where that differs (a link)
        let links: Vec<PathBuf> = out.iter().filter_map(|p| real_path(p).filter(|r| r != p)).collect();
        out.extend(links);
        out
    }

    /// PolicyManager.createForbiddenPaths: no component reads these
    fn forbidden(&self) -> [PathBuf; 3] {
        ["elasticsearch.yml", "jvm.options", "jvm.options.d"].map(|f| self.config.join(f))
    }

    /// FileAccessTree.canRead for the server's tree: below (or at) a
    /// readable path and not below (or at) a forbidden one.
    pub fn can_read(&self, path: &Path) -> bool {
        let path = normalize_path(path);
        let under = |p: &PathBuf| {
            let p = normalize_path(p);
            same_path(&p, &path) || is_parent(&p, &path)
        };
        !self.forbidden().iter().any(under) && self.readable().iter().any(under)
    }
}

/// Path.toRealPath of a path that exists: absolute, with its links
/// resolved (without the verbatim prefix Windows' canonical form has).
fn real_path(path: &Path) -> Option<PathBuf> {
    let real = std::fs::canonicalize(path).ok()?;
    let s = real.to_str()?;
    Some(match (s.strip_prefix(r"\\?\UNC\"), s.strip_prefix(r"\\?\")) {
        (Some(unc), _) => PathBuf::from(format!(r"\\{unc}")),
        (None, Some(local)) => PathBuf::from(local),
        _ => real,
    })
}

/// FileAccessTree.normalizePath: absolute, normalized, without a trailing
/// separator.
fn normalize_path(path: &Path) -> String {
    let mut s = absolute_normalized(path).display().to_string();
    while s.len() > 1 && s.ends_with(std::path::MAIN_SEPARATOR) {
        s.pop();
    }
    s
}

/// The comparison of the platform: case-sensitive on Linux, else not
/// (Character.toLowerCase on each char, String.regionMatches(true, ...)).
fn chars_equal(a: char, b: char) -> bool {
    if cfg!(target_os = "linux") {
        a == b
    } else {
        let lower = |c: char| core_codec_lucene::java_char::to_lower_case(c as u32);
        a == b || lower(a) == lower(b)
    }
}

fn starts_with(path: &str, prefix: &str) -> bool {
    let mut p = path.chars();
    prefix.chars().all(|c| p.next().is_some_and(|d| chars_equal(c, d)))
}

fn same_path(a: &str, b: &str) -> bool {
    a.chars().count() == b.chars().count() && starts_with(a, b)
}

/// FileAccessTreeComparison.isParent
fn is_parent(maybe_parent: &str, path: &str) -> bool {
    let n = maybe_parent.chars().count();
    starts_with(path, maybe_parent) && path.chars().nth(n) == Some(std::path::MAIN_SEPARATOR)
}

/// Path.resolve(other).toString() over the config directory: an absolute
/// `other` as it is, else joined below the directory, with the separators
/// a Path parses to (on Windows `/` becomes `\`), runs of them collapsed
/// and a trailing one dropped.
pub fn resolve_display(dir: &Path, other: &str) -> String {
    let sep = std::path::MAIN_SEPARATOR;
    let mut parsed = String::with_capacity(other.len());
    for c in other.chars() {
        let c = if cfg!(windows) && c == '/' { '\\' } else { c };
        if c == sep && parsed.ends_with(sep) && parsed.len() > 1 {
            continue;
        }
        parsed.push(c);
    }
    while parsed.len() > 1 && parsed.ends_with(sep) && !parsed.ends_with(&format!(":{sep}")) {
        parsed.pop();
    }
    if parsed.is_empty() {
        return dir.display().to_string();
    }
    if Path::new(&parsed).is_absolute() {
        return parsed;
    }
    format!("{}{sep}{parsed}", dir.display())
}

/// The NotEntitledException the server's read of `path` throws, as
/// FileAccessTree's check words it.
fn not_entitled(path: &str) -> String {
    format!(
        "component [(server)], module [org.elasticsearch.server], class [class org.elasticsearch.index.analysis.Analysis], \
         entitlement [file], operation [read], path [{path}]"
    )
}

/// Why a file of the config directory could not be read.
enum ReadFailure {
    /// the entitlement check refused it
    NotEntitled,
    /// an IOException: its type and message
    Io(&'static str, String),
}

/// A MalformedInputException of the UTF-8 decoder: the length of the
/// malformed input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MalformedInput {
    pub length: usize,
}

impl MalformedInput {
    /// The first malformed sequence of `bytes`, if any: the bytes of it
    /// the decoder rejects (at the end of the input, those left).
    fn of(bytes: &[u8]) -> Result<&str, MalformedInput> {
        std::str::from_utf8(bytes).map_err(|e| MalformedInput {
            length: e.error_len().unwrap_or(bytes.len() - e.valid_up_to()),
        })
    }

    /// The exception, as a cause
    pub fn exception(self) -> AnalysisError {
        AnalysisError::Wrapped { kind: "malformed_input_exception", reason: format!("Input length = {}", self.length), cause: None }
    }
}

/// Open and read `display` (the resolved path, as named) through the
/// server's entitlements.
fn read_file(env: &Environment, display: &str) -> Result<Vec<u8>, ReadFailure> {
    let path = Path::new(display);
    if !env.can_read(path) {
        return Err(ReadFailure::NotEntitled);
    }
    std::fs::read(path).map_err(|e| match e.kind() {
        // NoSuchFileException, AccessDeniedException: the path as their message
        std::io::ErrorKind::NotFound => ReadFailure::Io("no_such_file_exception", display.to_string()),
        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::IsADirectory => {
            ReadFailure::Io("access_denied_exception", display.to_string())
        }
        _ => ReadFailure::Io("i_o_exception", e.to_string()),
    })
}

/// The failures of Analysis.getWordList and getReaderFromFile, named by
/// the setting (`rules_path`) and the resolved path.
fn read_error(failure: ReadFailure, setting: &str, display: &str) -> AnalysisError {
    let wrapped = |kind: &'static str, reason: String, cause: Option<AnalysisError>| AnalysisError::Wrapped {
        kind,
        reason,
        cause: cause.map(Box::new),
    };
    match failure {
        ReadFailure::NotEntitled => {
            let reason = not_entitled(display);
            let io = wrapped(
                "i_o_exception",
                format!("org.elasticsearch.entitlement.bridge.NotEntitledException: {reason}"),
                Some(wrapped("not_entitled_exception", reason, None)),
            );
            wrapped("illegal_argument_exception", format!("Access denied trying to read file {setting}: {display}"), Some(io))
        }
        ReadFailure::Io(kind, message) => wrapped(
            "illegal_argument_exception",
            format!("IOException while reading {setting}: {display}"),
            Some(wrapped(kind, message, None)),
        ),
    }
}

/// The node has no config directory to read `setting` from.
fn no_config_dir(setting: &str) -> AnalysisError {
    AnalysisError::NotSupported(format!(
        "[{setting}] needs the node's config directory, and this node was started without path.home or ES_PATH_CONF"
    ))
}

/// BufferedReader.readLine over the decoded text: lines end at `\n`,
/// `\r` or `\r\n`.
fn read_lines(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        match rest.find(['\n', '\r']) {
            Some(i) => {
                out.push(&rest[..i]);
                let skip = if rest[i..].starts_with("\r\n") { 2 } else { 1 };
                rest = &rest[i + skip..];
            }
            None => {
                out.push(rest);
                break;
            }
        }
    }
    out
}

/// Analysis.loadWordList: the lines with text (Strings.hasText), without
/// those starting with `#` when comments are removed, each trimmed
/// (String.trim: the chars up to a space).
fn load_word_list(text: &str, remove_comments: bool) -> Vec<String> {
    read_lines(text)
        .into_iter()
        .filter(|w| w.chars().any(|c| !core_analysis_lucene::core::java_is_whitespace(c)))
        .filter(|w| !remove_comments || !w.starts_with('#'))
        .map(|w| w.trim_matches(|c: char| c <= ' ').to_string())
        .collect()
}

/// Analysis.getWordList over `<setting>` (a path in the config directory):
/// its word list (removeComments: lines starting with `#` dropped).
pub fn word_list(setting: &str, file: &str, remove_comments: bool) -> Result<Vec<String>, AnalysisError> {
    let env = installed().ok_or_else(|| no_config_dir(setting))?;
    let display = resolve_display(env.config_dir(), file);
    let bytes = read_file(env, &display).map_err(|f| read_error(f, setting, &display))?;
    // a CharacterCodingException while the lines are read
    let text = MalformedInput::of(&bytes).map_err(|m| AnalysisError::Wrapped {
        kind: "illegal_argument_exception",
        reason: format!("Unsupported character encoding detected while reading {setting}: {display} - files must be UTF-8 encoded"),
        cause: Some(Box::new(m.exception())),
    })?;
    Ok(load_word_list(text, remove_comments))
}

/// Analysis.getReaderFromFile for `<prefix>_path`: the file's text, or the
/// failure its reader meets while it is read (the caller's to report).
pub fn file_text(prefix: &str, file: &str) -> Result<Result<String, MalformedInput>, AnalysisError> {
    let setting = format!("{prefix}_path");
    let env = installed().ok_or_else(|| no_config_dir(&setting))?;
    let display = resolve_display(env.config_dir(), file);
    let bytes = read_file(env, &display).map_err(|f| read_error(f, &setting, &display))?;
    Ok(MalformedInput::of(&bytes).map(str::to_string))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_paths_are_plain_absolute_paths() {
        assert_eq!(real_path(Path::new("no/such/dir/here")), None);
        let here = real_path(Path::new(".")).unwrap();
        assert!(here.is_absolute());
        assert!(!here.to_str().unwrap().starts_with(r"\\?\"));
    }

    #[test]
    fn malformed_input_is_measured_as_the_decoder_measures_it() {
        assert_eq!(MalformedInput::of(b"ab\xffc"), Err(MalformedInput { length: 1 }));
        assert_eq!(MalformedInput::of(b"ab\xe2\x82"), Err(MalformedInput { length: 2 }));
        assert_eq!(MalformedInput::of("é".as_bytes()), Ok("é"));
    }

    #[test]
    fn word_lists_keep_trimmed_lines_with_text() {
        let text = "foo\n  bar  \n#comment\n\n  #indented\r\nbaz\rqux\u{a0}\n\t\n";
        assert_eq!(load_word_list(text, true), vec!["foo", "bar", "#indented", "baz", "qux\u{a0}"]);
        assert_eq!(load_word_list(text, false), vec!["foo", "bar", "#comment", "#indented", "baz", "qux\u{a0}"]);
    }

    #[test]
    fn the_server_reads_below_its_directories_but_not_its_launch_files() {
        let home = std::env::temp_dir().join("cz-env-test");
        let env = Environment::new(&home, None, &[home.join("d")], &[]);
        let config = env.config_dir().to_path_buf();
        assert!(env.can_read(&config.join("stopwords.txt")));
        assert!(env.can_read(&config.join("sub").join("x.txt")));
        assert!(env.can_read(&home.join("d").join("x")));
        assert!(!env.can_read(&config.join("jvm.options")));
        assert!(!env.can_read(&config.join("jvm.options.d").join("x")));
        assert!(!env.can_read(&config.join("sub").join("..").join("elasticsearch.yml")));
        assert!(!env.can_read(&home.join("NOTICE.txt")));
        assert!(!env.can_read(&config.join("..").join("bin").join("x")));
        // a sibling whose name starts with the directory's is not below it
        assert!(!env.can_read(&home.join("config2").join("x")));
    }

    #[test]
    fn paths_resolve_as_a_java_path_prints_them() {
        let dir = Path::new(if cfg!(windows) { r"C:\es\config" } else { "/es/config" });
        if cfg!(windows) {
            assert_eq!(resolve_display(dir, "sub/../jvm.options"), r"C:\es\config\sub\..\jvm.options");
            assert_eq!(resolve_display(dir, "a//b/"), r"C:\es\config\a\b");
            assert_eq!(resolve_display(dir, r"D:\x.txt"), r"D:\x.txt");
        } else {
            assert_eq!(resolve_display(dir, "sub/../jvm.options"), "/es/config/sub/../jvm.options");
            assert_eq!(resolve_display(dir, "a//b/"), "/es/config/a/b");
            assert_eq!(resolve_display(dir, "/x.txt"), "/x.txt");
        }
    }
}
