// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   plugins/PluginsUtils.java (findPluginDirs, checkForFailedPluginRemovals,
//     findBundles, readPluginBundle, verifyCompatibility, sortBundles)
//   plugins/PluginDescriptor.java (readFromProperties, the readers,
//     toString, toXContentFragment)
//   plugins/PluginsLoader.java (loadPluginsBundles, deploymentTargetPredicate,
//     createPluginsLoader, loadPluginLayer)
//   plugins/PluginsService.java (getRuntimeInfos, loadPluginClass, the
//     official plugins of plugins.txt)
//   plugins/PluginRuntimeInfo.java, plugins/PluginBundle.java (hashCode)
//   common/io/FileSystemUtils.java (isAccessibleDirectory, isDesktopServicesStore)
//   rest/action/cat/RestPluginsAction.java (the rows)
//   libs/core/src/main/java/org/elasticsearch/jdk/JarHell.java (checkJavaVersion)
//   common/Strings.java (delimitedListToStringArray)
//
// The plugins of a node, as Elasticsearch finds them: each entry of
// <path.home>/plugins holds a plugin-descriptor.properties (read with the
// JDK's Properties format: cr-java-util), checked as Elasticsearch checks
// it. Elasticsearch then loads the descriptor's classname from the
// plugin's jars; this node has no class loader, so a plugin's code is
// compiled into it, and the classname picks it: a descriptor naming a
// class this node does not hold fails the start as Elasticsearch fails on
// a class it cannot find. Installing a plugin is writing its descriptor
// (the plugin command of cz-node).

use std::path::{Path, PathBuf};

use crate::json::string;

/// PluginDescriptor.INTERNAL_DESCRIPTOR_FILENAME
pub const INTERNAL_DESCRIPTOR_FILENAME: &str = "plugin-descriptor.properties";
/// PluginDescriptor.STABLE_DESCRIPTOR_FILENAME
pub const STABLE_DESCRIPTOR_FILENAME: &str = "stable-plugin-descriptor.properties";

/// Build.current().version()
const CURRENT_VERSION: &str = "9.6.0";

/// The JDK bundled with the 9.6.0 distribution (Runtime.version() of the
/// node Elasticsearch runs; specs/jdk-util/README.md): its feature
/// release and its text.
const RUNTIME_FEATURE: u32 = 27;
const RUNTIME_VERSION: &str = "27.0.1.1+4-22";

/// A plugin whose code this node holds, by the class its descriptor names.
pub struct CompiledIn {
    /// the plugin's name (its build file's, as its descriptor gives it)
    pub name: &'static str,
    pub description: &'static str,
    pub classname: &'static str,
    pub extended_plugins: &'static [&'static str],
    /// what the plugin registers when the node loads it
    install: fn(),
}

/// The plugins of the default distribution's plugins/ directory whose code
/// this node holds (each plugin's build.gradle: esplugin description,
/// classname, extendedPlugins).
pub const COMPILED_IN: &[CompiledIn] = &[
    CompiledIn {
        name: "analysis-nori",
        description: "The Korean (nori) Analysis plugin integrates Lucene nori analysis module into elasticsearch.",
        classname: "org.elasticsearch.plugin.analysis.nori.AnalysisNoriPlugin",
        extended_plugins: &[],
        install: es_data::analysis::nori::install,
    },
    CompiledIn {
        name: "analysis-smartcn",
        description: "Smart Chinese Analysis plugin integrates Lucene Smart Chinese analysis module into elasticsearch.",
        classname: "org.elasticsearch.plugin.analysis.smartcn.AnalysisSmartChinesePlugin",
        extended_plugins: &[],
        install: es_data::analysis::smartcn::install,
    },
    CompiledIn {
        name: "mapper-annotated-text",
        description: "The Mapper Annotated_text plugin adds support for text fields with markup used to inject annotation tokens into the index.",
        classname: "org.elasticsearch.index.mapper.annotatedtext.AnnotatedTextPlugin",
        extended_plugins: &[],
        install: es_data::mapping::annotated_text::install,
    },
    CompiledIn {
        name: "mapper-murmur3",
        description: "The Mapper Murmur3 plugin allows to compute hashes of a field's values at index-time and to store them in the index.",
        classname: "org.elasticsearch.plugin.mapper.MapperMurmur3Plugin",
        extended_plugins: &["lang-painless"],
        install: es_data::mapping::murmur3::install,
    },
    CompiledIn {
        name: "mapper-size",
        description: "The Mapper Size plugin allows document to record their uncompressed size at index time.",
        classname: "org.elasticsearch.plugin.mapper.MapperSizePlugin",
        extended_plugins: &[],
        install: es_data::mapping::size::install,
    },
    CompiledIn {
        name: "store-smb",
        description: "The Store SMB plugin adds support for SMB stores.",
        classname: "org.elasticsearch.plugin.store.smb.SMBStorePlugin",
        extended_plugins: &[],
        install: es_index::store_type::install_smb,
    },
];

/// PluginsService.officialPlugins: plugins.txt of the server jar
const OFFICIAL_PLUGINS: &[&str] = &[
    "analysis-icu",
    "analysis-kuromoji",
    "analysis-nori",
    "analysis-phonetic",
    "analysis-smartcn",
    "analysis-stempel",
    "analysis-ukrainian",
    "discovery-azure-classic",
    "discovery-ec2",
    "discovery-gce",
    "mapper-annotated-text",
    "mapper-murmur3",
    "mapper-size",
    "repository-hdfs",
    "store-smb",
];

/// An exception that fails the node's start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginError {
    pub class: &'static str,
    pub message: String,
}

impl std::fmt::Display for PluginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.class, self.message)
    }
}

fn iae(message: String) -> PluginError {
    PluginError { class: "java.lang.IllegalArgumentException", message }
}

fn ise(message: String) -> PluginError {
    PluginError { class: "java.lang.IllegalStateException", message }
}

/// PluginDescriptor.DeploymentTarget
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeploymentTarget {
    StatefulOnly,
    StatelessOnly,
    All,
}

impl DeploymentTarget {
    fn name(self) -> &'static str {
        match self {
            DeploymentTarget::StatefulOnly => "STATEFUL_ONLY",
            DeploymentTarget::StatelessOnly => "STATELESS_ONLY",
            DeploymentTarget::All => "ALL",
        }
    }
}

/// A plugin's PluginDescriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginDescriptor {
    pub name: String,
    pub description: String,
    pub version: String,
    pub elasticsearch_version: String,
    pub java_version: String,
    /// None for a stable plugin
    pub classname: Option<String>,
    pub module_name: Option<String>,
    pub extended_plugins: Vec<String>,
    pub has_native_controller: bool,
    pub licensed: bool,
    pub is_modular: bool,
    pub is_stable: bool,
    pub deployment_target: DeploymentTarget,
    pub native_controller_enabled_settings: Vec<String>,
}

/// A loaded plugin: its descriptor and its official flag (PluginRuntimeInfo).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedPlugin {
    pub descriptor: PluginDescriptor,
    pub is_official: bool,
}

/// The descriptor's properties as a HashMap (Collectors.toMap over
/// stringPropertyNames), keys in their order of appearance; `capacity`:
/// the HashMap's table size once every key was put, which orders the
/// keys left over.
struct PropsMap {
    entries: Vec<(String, String)>,
    capacity: usize,
}

impl PropsMap {
    fn new(entries: Vec<(String, String)>) -> PropsMap {
        let mut capacity = 16usize;
        while entries.len() * 4 > capacity * 3 {
            capacity *= 2;
        }
        PropsMap { entries, capacity }
    }

    fn remove(&mut self, key: &str) -> Option<String> {
        let i = self.entries.iter().position(|(k, _)| k == key)?;
        Some(self.entries.remove(i).1)
    }

    /// keySet().toString(): HashMap order (the bucket of each key's hash;
    /// keys of one bucket in their order of appearance)
    fn key_set(&self) -> String {
        let bucket = |k: &str| {
            let h = core_codec_lucene::java_hash::string_hash_code(k) as u32;
            (h ^ (h >> 16)) as usize & (self.capacity - 1)
        };
        let mut keys: Vec<(usize, usize, &str)> =
            self.entries.iter().enumerate().map(|(i, (k, _))| (bucket(k), i, k.as_str())).collect();
        keys.sort();
        format!("[{}]", keys.iter().map(|(_, _, k)| *k).collect::<Vec<_>>().join(", "))
    }
}

/// PluginDescriptor.readNonEmptyString
fn read_non_empty_string(props: &mut PropsMap, plugin_id: &str, name: &str) -> Result<String, PluginError> {
    match props.remove(name) {
        Some(v) if !java_is_blank(&v) => Ok(v),
        _ => Err(iae(format!("property [{name}] is missing for plugin [{plugin_id}]"))),
    }
}

/// PluginDescriptor.readString
fn read_string(props: &mut PropsMap, plugin_id: &str, name: &str) -> Result<String, PluginError> {
    props.remove(name).ok_or_else(|| iae(format!("property [{name}] is missing for plugin [{plugin_id}]")))
}

/// PluginDescriptor.readBoolean: Booleans.parseBoolean(raw, false)
fn read_boolean(props: &mut PropsMap, plugin_id: &str, name: &str) -> Result<bool, PluginError> {
    let raw = props.remove(name);
    match raw.as_deref() {
        // Strings.hasText: null, empty or all white space is the default
        None => Ok(false),
        Some(v) if v.chars().all(char::is_whitespace) => Ok(false),
        Some("true") => Ok(true),
        Some("false") => Ok(false),
        Some(v) => Err(iae(format!(
            "property [{name}] must be [true], [false], or unspecified but was [{v}] for plugin [{plugin_id}]"
        ))),
    }
}

/// String.isBlank: empty or only white space (Character.isWhitespace)
fn java_is_blank(s: &str) -> bool {
    s.chars().all(crate::rest::java_is_whitespace)
}

/// PluginDescriptor.readJavaVersion with JarHell.checkJavaVersion: the
/// runtime's feature release must not be lower than the target's.
/// Runtime.Version.parse is the JDK's: a version given as one feature
/// number is read here, any other form is refused as not supported.
fn check_java_version(resource: &str, target: &str) -> Result<(), PluginError> {
    let feature: u32 = match target.parse() {
        Ok(f) if !target.starts_with('0') && !target.starts_with('+') => f,
        _ => {
            return Err(PluginError {
                class: "java.lang.UnsupportedOperationException",
                message: format!(
                    "the java.version [{target}] of {resource} is not supported yet: only a feature release number is read"
                ),
            })
        }
    };
    if RUNTIME_FEATURE < feature {
        return Err(ise(format!("{resource} requires Java {target}:, your system: {RUNTIME_VERSION}")));
    }
    Ok(())
}

/// PluginDescriptor.readDeploymentTarget
fn read_deployment_target(props: &mut PropsMap, plugin_id: &str) -> Result<DeploymentTarget, PluginError> {
    let Some(raw) = props.remove("deployment.target") else { return Ok(DeploymentTarget::All) };
    // DeploymentTarget.valueOf(raw.trim()): String.trim strips chars <= U+0020
    match raw.trim_matches(|c: char| c <= ' ') {
        "STATEFUL_ONLY" => Ok(DeploymentTarget::StatefulOnly),
        "STATELESS_ONLY" => Ok(DeploymentTarget::StatelessOnly),
        "ALL" => Ok(DeploymentTarget::All),
        _ => Err(iae(format!(
            "Descriptor of plugin [{plugin_id}] contains invalid deployment.target [{raw}], expected one of [STATEFUL_ONLY, STATELESS_ONLY, ALL]"
        ))),
    }
}

/// Strings.delimitedListToStringArray(s, ","): every piece, empty ones
/// included, none for an empty string
fn delimited_list(s: &str) -> Vec<String> {
    if s.is_empty() {
        return Vec::new();
    }
    s.split(',').map(str::to_string).collect()
}

/// PluginDescriptor.readerInternalDescriptor
fn read_internal(props: &mut PropsMap, filename: &str) -> Result<PluginDescriptor, PluginError> {
    let name = read_non_empty_string(props, filename, "name")?;
    let description = read_string(props, &name, "description")?;
    let version = read_string(props, &name, "version")?;
    let elasticsearch_version = read_non_empty_string(props, &name, "elasticsearch.version")?;
    let java_version = read_non_empty_string(props, &name, "java.version")?;
    check_java_version(&format!("plugin {name}"), &java_version)?;
    let extended_plugins = props.remove("extended.plugins").map(|s| delimited_list(&s)).unwrap_or_default();
    let has_native_controller = read_boolean(props, &name, "has.native.controller")?;
    let native_controller_enabled_settings =
        props.remove("native.controller.enabled.settings").map(|s| delimited_list(&s)).unwrap_or_default();
    let classname = read_non_empty_string(props, &name, "classname")?;
    let module_name = props.remove("modulename").filter(|m| !java_is_blank(m));
    let licensed = read_boolean(props, &name, "licensed")?;
    let deployment_target = read_deployment_target(props, &name)?;
    Ok(PluginDescriptor {
        is_modular: module_name.is_some(),
        name,
        description,
        version,
        elasticsearch_version,
        java_version,
        classname: Some(classname),
        module_name,
        extended_plugins,
        has_native_controller,
        licensed,
        is_stable: false,
        deployment_target,
        native_controller_enabled_settings,
    })
}

/// PluginDescriptor.readerStableDescriptor
fn read_stable(props: &mut PropsMap, filename: &str) -> Result<PluginDescriptor, PluginError> {
    let name = read_non_empty_string(props, filename, "name")?;
    let description = read_string(props, &name, "description")?;
    let version = read_string(props, &name, "version")?;
    let elasticsearch_version = read_non_empty_string(props, &name, "elasticsearch.version")?;
    let java_version = read_non_empty_string(props, &name, "java.version")?;
    check_java_version(&format!("plugin {name}"), &java_version)?;
    let is_modular = read_boolean(props, &name, "modular")?;
    let deployment_target = read_deployment_target(props, &name)?;
    Ok(PluginDescriptor {
        name,
        description,
        version,
        elasticsearch_version,
        java_version,
        classname: None,
        module_name: None,
        extended_plugins: Vec::new(),
        has_native_controller: false,
        licensed: false,
        is_modular,
        is_stable: true,
        deployment_target,
        native_controller_enabled_settings: Vec::new(),
    })
}

/// The file name of a path, as Path.getFileName().toString() gives it.
fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// PluginDescriptor.readFromProperties
pub fn read_from_properties(plugin_dir: &Path) -> Result<PluginDescriptor, PluginError> {
    let internal = plugin_dir.join(INTERNAL_DESCRIPTOR_FILENAME);
    let stable = plugin_dir.join(STABLE_DESCRIPTOR_FILENAME);
    let name = file_name(plugin_dir);
    let (file, stable_reader) = match (internal.exists(), stable.exists()) {
        (true, true) => {
            return Err(ise(format!(
                "Plugin [{name}] has both stable and internal descriptor properties. Only one may exist."
            )))
        }
        (false, false) => return Err(ise(format!("Plugin [{name}] is missing a descriptor properties file."))),
        (true, false) => (internal, false),
        (false, true) => (stable, true),
    };
    // readPluginBundle: an IOException while reading
    let bytes = std::fs::read(&file).map_err(|e| {
        ise(format!("Could not load plugin descriptor for plugin directory [{name}]; caused by: {e}"))
    })?;
    // Properties.load: its one exception propagates
    let pairs = cr_java_util::properties::load(&bytes).map_err(|e| iae(e.message().to_string()))?;
    let pairs = pairs
        .into_iter()
        .map(|(k, v)| (String::from_utf16_lossy(&k), String::from_utf16_lossy(&v)))
        .collect();
    let mut props = PropsMap::new(pairs);
    let filename = file_name(&file);
    let descriptor = if stable_reader { read_stable(&mut props, &filename)? } else { read_internal(&mut props, &filename)? };
    if !props.entries.is_empty() {
        return Err(iae(format!(
            "Unknown properties for plugin [{}] in plugin descriptor: {}",
            descriptor.name,
            props.key_set()
        )));
    }
    Ok(descriptor)
}

impl PluginDescriptor {
    /// PluginDescriptor.toString: its lines joined by the line separator
    pub fn to_text(&self) -> String {
        let list = |v: &[String]| format!("[{}]", v.join(", "));
        [
            "- Plugin information:".to_string(),
            format!("Name: {}", self.name),
            format!("Description: {}", self.description),
            format!("Version: {}", self.version),
            format!("Elasticsearch Version: {}", self.elasticsearch_version),
            format!("Java Version: {}", self.java_version),
            format!("Native Controller: {}", self.has_native_controller),
            format!("Native Controller Enabled Settings: {}", list(&self.native_controller_enabled_settings)),
            format!("Licensed: {}", self.licensed),
            format!("Extended Plugins: {}", list(&self.extended_plugins)),
            format!(" * Classname: {}", self.classname.as_deref().unwrap_or("null")),
            format!("Deployment Target: {}", self.deployment_target.name()),
        ]
        .join(if cfg!(windows) { "\r\n" } else { "\n" })
    }

    /// PluginDescriptor.toXContentFragment
    pub fn xcontent_fields(&self) -> String {
        let list = |v: &[String]| format!("[{}]", v.iter().map(|s| string(s)).collect::<Vec<_>>().join(","));
        format!(
            r#""name":{},"version":{},"elasticsearch_version":{},"java_version":{},"description":{},"classname":{},"extended_plugins":{},"has_native_controller":{},"native_controller_enabled_settings":{},"licensed":{}"#,
            string(&self.name),
            string(&self.version),
            string(&self.elasticsearch_version),
            string(&self.java_version),
            string(&self.description),
            self.classname.as_deref().map_or("null".to_string(), string),
            list(&self.extended_plugins),
            self.has_native_controller,
            list(&self.native_controller_enabled_settings),
            self.licensed
        )
    }
}

impl LoadedPlugin {
    /// PluginRuntimeInfo.toXContent: an official plugin has no API info
    pub fn to_json(&self) -> String {
        format!(r#"{{{},"is_official":{}}}"#, self.descriptor.xcontent_fields(), self.is_official)
    }
}

/// PluginsUtils.findPluginDirs
fn find_plugin_dirs(root: &Path) -> Result<Vec<PathBuf>, PluginError> {
    let mut plugins = Vec::new();
    let mut seen = std::collections::HashSet::new();
    if !root.exists() {
        return Ok(plugins);
    }
    let entries = std::fs::read_dir(root).map_err(|e| ise(format!("Unable to initialize plugins; caused by: {e}")))?;
    for entry in entries {
        let path = entry.map_err(|e| ise(format!("Unable to initialize plugins; caused by: {e}")))?.path();
        let filename = file_name(&path);
        // FileSystemUtils.isDesktopServicesStore (macOS only)
        let desktop_services_store = cfg!(target_os = "macos") && path.is_file() && filename == ".DS_Store";
        if desktop_services_store || filename.starts_with(".removing-") || filename == ".elasticsearch-plugins.yml.cache" {
            continue;
        }
        if !seen.insert(filename) {
            return Err(ise(format!("duplicate plugin: {}", path.display())));
        }
        plugins.push(path);
    }
    Ok(plugins)
}

/// PluginsUtils.checkForFailedPluginRemovals
fn check_for_failed_plugin_removals(dir: &Path) -> Result<(), PluginError> {
    let entries = std::fs::read_dir(dir).map_err(|e| ise(format!("Unable to initialize plugins; caused by: {e}")))?;
    for entry in entries.flatten() {
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if let Some(name) = file_name.strip_prefix(".removing-") {
            return Err(ise(format!(
                "found file [{}] from a failed attempt to remove the plugin [{name}]; execute [elasticsearch-plugin remove {name}]",
                entry.path().display()
            )));
        }
    }
    Ok(())
}

/// The plugins of a node and what they register, as PluginsLoader and
/// PluginsService load them from `<home>/plugins`: Elasticsearch's order
/// of a HashSet<PluginBundle> (PluginBundle.hashCode: Objects.hash of the
/// descriptor, whose hashCode is its name's). `modules`: the names of the
/// node's modules, which plugins may extend.
pub fn load(plugins_dir: &Path, modules: &[&str]) -> Result<Vec<LoadedPlugin>, PluginError> {
    // FileSystemUtils.isAccessibleDirectory: otherwise no plugins
    if !plugins_dir.is_dir() || std::fs::read_dir(plugins_dir).is_err() {
        return Ok(Vec::new());
    }
    check_for_failed_plugin_removals(plugins_dir)?;
    // findBundles: a stateful node excludes the STATELESS_ONLY plugins
    let mut bundles: Vec<PluginDescriptor> = Vec::new();
    for dir in find_plugin_dirs(plugins_dir)? {
        let descriptor = read_from_properties(&dir)?;
        if descriptor.deployment_target == DeploymentTarget::StatelessOnly {
            continue;
        }
        if bundles.iter().any(|b| b.name == descriptor.name) {
            return Err(ise(format!("duplicate plugin: {}", descriptor.to_text())));
        }
        bundles.push(descriptor);
    }
    let hashes: Vec<i32> =
        bundles.iter().map(|b| 31i32.wrapping_add(core_codec_lucene::java_hash::string_hash_code(&b.name))).collect();
    let order = core_codec_lucene::java_hash::hash_code_order(&hashes);
    let bundles: Vec<PluginDescriptor> = order.into_iter().map(|i| bundles[i].clone()).collect();
    // PluginsUtils.sortBundles over the modules, then the plugins: each
    // extended plugin must exist, without cycles
    for b in &bundles {
        sort_check(b, &bundles, modules, &mut Vec::new())?;
    }
    let mut loaded = Vec::new();
    for b in &bundles {
        verify_compatibility(b)?;
        compiled_in(b)?;
        loaded.push(LoadedPlugin { is_official: OFFICIAL_PLUGINS.contains(&b.name.as_str()), descriptor: b.clone() });
    }
    Ok(loaded)
}

static LOADED: std::sync::OnceLock<Vec<LoadedPlugin>> = std::sync::OnceLock::new();

/// The node's start: the loaded plugins register what they add (each
/// plugin's MapperPlugin and the like), and become the node's plugins.
pub fn activate(plugins: Vec<LoadedPlugin>) {
    for p in &plugins {
        if let Some(c) = COMPILED_IN.iter().find(|c| Some(c.classname) == p.descriptor.classname.as_deref()) {
            (c.install)();
        }
    }
    let _ = LOADED.set(plugins);
}

/// This node's plugins (PluginsService.info().getPluginInfos()'s set, in
/// its order); none unless the node loaded some.
pub fn loaded() -> &'static [LoadedPlugin] {
    LOADED.get().map_or(&[], Vec::as_slice)
}

/// PluginsUtils.addSortedBundle's checks
fn sort_check(
    b: &PluginDescriptor,
    bundles: &[PluginDescriptor],
    modules: &[&str],
    stack: &mut Vec<String>,
) -> Result<(), PluginError> {
    if stack.contains(&b.name) {
        let mut msg = String::from("Cycle found in plugin dependencies: ");
        for s in stack.iter() {
            msg.push_str(s);
            msg.push_str(" -> ");
        }
        msg.push_str(&b.name);
        return Err(ise(msg));
    }
    stack.push(b.name.clone());
    for dep in &b.extended_plugins {
        if modules.contains(&dep.as_str()) {
            continue;
        }
        let Some(d) = bundles.iter().find(|x| &x.name == dep) else {
            return Err(ise(format!("Missing plugin [{dep}], dependency of [{}]", b.name)));
        };
        sort_check(d, bundles, modules, stack)?;
    }
    stack.pop();
    Ok(())
}

/// PluginsUtils.verifyCompatibility of a classic plugin (a stable plugin
/// is refused when its class is looked up)
fn verify_compatibility(b: &PluginDescriptor) -> Result<(), PluginError> {
    if !b.is_stable && b.elasticsearch_version != CURRENT_VERSION {
        return Err(iae(format!(
            "Plugin [{}] was built for Elasticsearch version {} but version {CURRENT_VERSION} is running",
            b.name, b.elasticsearch_version
        )));
    }
    check_java_version(&b.name, &b.java_version)
}

/// PluginsService.loadPluginClass: the compiled-in plugin of the
/// descriptor's class. What this node cannot load is refused explicitly:
/// a stable plugin (its named components are scanned from its jars), a
/// native controller (a program of the plugin), and a classname of a
/// compiled-in plugin under another plugin's name (DIVERGENCES D-0131).
fn compiled_in(b: &PluginDescriptor) -> Result<&'static CompiledIn, PluginError> {
    let unsupported = |message: String| PluginError { class: "java.lang.UnsupportedOperationException", message };
    if b.is_stable {
        return Err(unsupported(format!(
            "stable plugin [{}] is not supported yet: this node loads only the plugins compiled into it",
            b.name
        )));
    }
    let classname = b.classname.as_deref().unwrap_or_default();
    let Some(compiled) = COMPILED_IN.iter().find(|c| c.classname == classname) else {
        return Err(PluginError {
            class: "org.elasticsearch.ElasticsearchException",
            message: format!("Could not find plugin class [{classname}]"),
        });
    };
    if b.has_native_controller {
        return Err(unsupported(format!("the native controller of plugin [{}] is not supported yet", b.name)));
    }
    if compiled.name != b.name {
        return Err(unsupported(format!(
            "plugin [{}] names the class of plugin [{}], which is supported under its own name only",
            b.name, compiled.name
        )));
    }
    Ok(compiled)
}

/// The descriptor this node's plugin command writes for a compiled-in
/// plugin: the keys Elasticsearch's build writes for it.
pub fn descriptor_text(p: &CompiledIn) -> String {
    format!(
        "# Elasticsearch plugin descriptor file\ndescription={}\nversion={CURRENT_VERSION}\nname={}\njava.version=21\nelasticsearch.version={CURRENT_VERSION}\nclassname={}\nextended.plugins={}\nhas.native.controller=false\n",
        p.description,
        p.name,
        p.classname,
        p.extended_plugins.join(",")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cz-plugins-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    const SIZE: &str = "description=d\nversion=9.6.0\nname=mapper-size\njava.version=21\nelasticsearch.version=9.6.0\nclassname=org.elasticsearch.plugin.mapper.MapperSizePlugin\n";

    #[test]
    fn descriptors() {
        let d = dir("descriptors");
        let p = d.join("x");
        std::fs::create_dir_all(&p).unwrap();
        assert_eq!(read_from_properties(&p).unwrap_err().message, "Plugin [x] is missing a descriptor properties file.");
        write(&p.join(INTERNAL_DESCRIPTOR_FILENAME), "name=x\n");
        write(&p.join(STABLE_DESCRIPTOR_FILENAME), "name=x\n");
        assert!(read_from_properties(&p).unwrap_err().message.contains("has both stable and internal"));
        std::fs::remove_file(p.join(STABLE_DESCRIPTOR_FILENAME)).unwrap();
        assert_eq!(
            read_from_properties(&p).unwrap_err().message,
            "property [description] is missing for plugin [x]"
        );
        write(&p.join(INTERNAL_DESCRIPTOR_FILENAME), "version=1\n");
        assert_eq!(
            read_from_properties(&p).unwrap_err().message,
            "property [name] is missing for plugin [plugin-descriptor.properties]"
        );
        write(&p.join(INTERNAL_DESCRIPTOR_FILENAME), &format!("{SIZE}has.native.controller=yes\n"));
        assert_eq!(
            read_from_properties(&p).unwrap_err().message,
            "property [has.native.controller] must be [true], [false], or unspecified but was [yes] for plugin [mapper-size]"
        );
        write(&p.join(INTERNAL_DESCRIPTOR_FILENAME), &format!("{SIZE}deployment.target=x\n"));
        assert_eq!(
            read_from_properties(&p).unwrap_err().message,
            "Descriptor of plugin [mapper-size] contains invalid deployment.target [x], expected one of [STATEFUL_ONLY, STATELESS_ONLY, ALL]"
        );
        write(&p.join(INTERNAL_DESCRIPTOR_FILENAME), &SIZE.replace("java.version=21", "java.version=28"));
        let e = read_from_properties(&p).unwrap_err();
        assert_eq!(e.to_string(), "java.lang.IllegalStateException: plugin mapper-size requires Java 28:, your system: 27.0.1.1+4-22");
        // HashMap order: "a" in bucket 1, "b" in bucket 2
        write(&p.join(INTERNAL_DESCRIPTOR_FILENAME), &format!("{SIZE}b=1\na=2\n"));
        assert_eq!(
            read_from_properties(&p).unwrap_err().message,
            "Unknown properties for plugin [mapper-size] in plugin descriptor: [a, b]"
        );
        write(&p.join(INTERNAL_DESCRIPTOR_FILENAME), &format!("{SIZE}extended.plugins=a,,b\nmodulename= \n"));
        let ok = read_from_properties(&p).unwrap();
        assert_eq!(ok.extended_plugins, vec!["a", "", "b"]);
        assert_eq!(ok.module_name, None);
        assert_eq!(ok.deployment_target, DeploymentTarget::All);
        let _ = std::fs::remove_dir_all(&d);
    }

    fn compiled_in_named(name: &str) -> &'static CompiledIn {
        COMPILED_IN.iter().find(|c| c.name == name).expect("compiled in")
    }

    #[test]
    fn loading() {
        let d = dir("loading");
        assert!(load(&d.join("none"), &[]).unwrap().is_empty());
        write(&d.join("mapper-size").join(INTERNAL_DESCRIPTOR_FILENAME), &descriptor_text(compiled_in_named("mapper-size")));
        let loaded = load(&d, &[]).unwrap();
        assert_eq!(loaded.len(), 1);
        assert!(loaded[0].is_official);
        assert!(loaded[0].to_json().starts_with(r#"{"name":"mapper-size","version":"9.6.0","elasticsearch_version":"9.6.0","java_version":"21","#));
        assert!(loaded[0].to_json().ends_with(r#""native_controller_enabled_settings":[],"licensed":false,"is_official":true}"#));
        // a class this node does not hold
        write(&d.join("other").join(INTERNAL_DESCRIPTOR_FILENAME), &SIZE.replace("mapper-size", "other").replace("MapperSizePlugin", "Other"));
        assert_eq!(
            load(&d, &[]).unwrap_err().to_string(),
            "org.elasticsearch.ElasticsearchException: Could not find plugin class [org.elasticsearch.plugin.mapper.Other]"
        );
        std::fs::remove_dir_all(d.join("other")).unwrap();
        // a dependency that is neither a module nor a plugin
        write(&d.join("mapper-size").join(INTERNAL_DESCRIPTOR_FILENAME), &format!("{SIZE}extended.plugins=lang-painless\n"));
        assert_eq!(load(&d, &["lang-painless"]).unwrap().len(), 1);
        assert_eq!(
            load(&d, &[]).unwrap_err().message,
            "Missing plugin [lang-painless], dependency of [mapper-size]"
        );
        write(&d.join("mapper-size").join(INTERNAL_DESCRIPTOR_FILENAME), &SIZE.replace("elasticsearch.version=9.6.0", "elasticsearch.version=9.5.0"));
        assert_eq!(
            load(&d, &[]).unwrap_err().message,
            "Plugin [mapper-size] was built for Elasticsearch version 9.5.0 but version 9.6.0 is running"
        );
        std::fs::create_dir_all(d.join(".removing-mapper-size")).unwrap();
        assert!(load(&d, &[]).unwrap_err().message.starts_with("found file ["));
        let _ = std::fs::remove_dir_all(&d);
    }
}
