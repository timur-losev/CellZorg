// SPDX-License-Identifier: AGPL-3.0-only
// Method: original.
//
// Usage: cz-node [--data <path.data>] [-E key=value ...]
//        cz-node <listen-addr> --data <path.data> [-E key=value ...]
//        cz-node <listen-addr> <index-name>=<shard-index-dir> ... [-E key=value ...]
// -E sets a node setting (node.name, cluster.name), as on Elasticsearch's
// command line; both `-E key=value` and `-Ekey=value` are accepted.
// -Dkey=value sets a system property, as the JVM options of Elasticsearch
// do: the -D options of ES_JAVA_OPTS first, then those of the command
// line (a feature flag reads es.<name>_feature_flag_enabled).
// Without a listen address the node starts as Elasticsearch does: the
// http.* and network.* settings place the HTTP server (by default the
// loopback addresses, on the first free port of 9200-9300), and the data
// path is --data, else path.data, else <path.home>/data. A listen address
// (the test form) binds that one socket instead.
// With --data the node locks the data path and leads its persisted cluster
// state (bootstrapping one on an empty path): the indices it can serve are
// writable (index, bulk, get, refresh, flush, delete), the others are served
// read-only. The name=dir
// form serves read-only _search/_count from each directory's latest commit.
//
// cz-node plugin list|install <name>...|remove <name>... -Epath.home=<home>
// manages the plugins of <home>/plugins (the node loads them at start).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use es_rest::action::{IndexEntry, Node, NodeSettings};
use es_rest::http::{serve, serve_listeners};

fn main() {
    // the plugin command (the distribution's elasticsearch-plugin)
    if std::env::args().nth(1).as_deref() == Some("plugin") {
        std::process::exit(plugin_command(std::env::args().skip(2).collect()));
    }
    let mut args = Vec::new();
    let mut settings = Vec::new();
    let mut jvm_options: Vec<String> =
        std::env::var("ES_JAVA_OPTS").unwrap_or_default().split_whitespace().map(str::to_string).collect();
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.strip_prefix("-E") {
            Some("") => settings.push(it.next().unwrap_or_default()),
            Some(kv) => settings.push(kv.to_string()),
            None if a.starts_with("-D") => jvm_options.push(a),
            None => args.push(a),
        }
    }
    es_data::feature_flags::set_system_properties(es_data::feature_flags::system_properties_of(
        jvm_options.iter().map(String::as_str),
    ));
    if let Err(e) = es_data::feature_flags::check_flags() {
        eprintln!("{e}");
        std::process::exit(1);
    }
    // the test form names its listen address first
    let listen = match args.first() {
        Some(a) if a != "--data" => Some(args.remove(0)),
        _ => None,
    };
    let usage = || {
        eprintln!("usage: cz-node [--data <path.data>] [-E key=value ...]\n       cz-node <listen-addr> --data <path.data> [-E key=value ...]\n       cz-node <listen-addr> <index>=<shard-index-dir> ... [-E key=value ...]");
        std::process::exit(2);
    };
    if (listen.is_some() && args.is_empty()) || (args.first().map(String::as_str) == Some("--data") && args.len() != 2) {
        usage();
    }
    if let Err(e) = NodeSettings::check_command_line(&settings) {
        // Command.printUserException
        eprintln!("\nERROR: {e}, with exit code 64");
        std::process::exit(64);
    }
    // The config directory (ES_PATH_CONF, as the launch scripts pass it,
    // else <home>/config) and its elasticsearch.yml, under the -E settings
    // (InternalSettingsPreparer.prepareEnvironment)
    let config = std::env::var_os("ES_PATH_CONF").filter(|c| !c.is_empty()).map(PathBuf::from);
    let input: Option<Vec<(String, String)>> =
        settings.iter().map(|p| p.split_once('=').map(|(k, v)| (k.to_string(), v.to_string()))).collect();
    if let Some(input) = input {
        let home = input.iter().rev().find(|(k, _)| k == "path.home").map(|(_, v)| PathBuf::from(v));
        let config_dir = match (&config, &home) {
            (Some(config), _) => Some(config.clone()),
            (None, Some(home)) => Some(es_data::environment::absolute_normalized(home).join("config")),
            (None, None) => None,
        };
        // Environment's constructor throws an IllegalStateException, which
        // Command.main answers with ExitCodes.CODE_ERROR
        if config.is_some() && home.is_none() {
            eprintln!("java.lang.IllegalStateException: path.home is not configured");
            std::process::exit(70);
        }
        let getenv = |name: &str| std::env::var(name).ok();
        let prepared = es_rest::settings_file::prepare(config_dir.as_deref(), &input, &getenv).unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(70); // ExitCodes.CODE_ERROR
        });
        settings = es_rest::settings_file::to_pairs(&prepared);
    }
    let mut settings = NodeSettings::parse(&settings).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(78); // ExitCodes.CONFIG
    });
    // the data path: --data, else path.data, else <home>/data
    // (Environment.PATH_DATA_SETTING's default), resolved as Environment
    // resolves it
    let data_path: Option<PathBuf> = match args.first().map(String::as_str) {
        Some("--data") => args.get(1).map(PathBuf::from),
        Some(_) => None,
        None => settings
            .data_path
            .clone()
            .or_else(|| settings.home.as_ref().map(|h| h.join("data")))
            .map(|d| es_data::environment::absolute_normalized(&d)),
    };
    if args.is_empty() && data_path.is_none() {
        eprintln!("java.lang.IllegalStateException: path.home is not configured");
        std::process::exit(70);
    }
    if let Some(d) = &data_path {
        args = vec!["--data".to_string(), d.display().to_string()];
    }
    // the transport layer, bound before the HTTP server as TransportService
    // starts first (TcpTransport.bindServer); it serves its connections once
    // the local node is known
    let transport_listeners = match es_rest::network::bind_transport(&settings.transport, &settings.http) {
        Ok(bound) => {
            eprintln!("  {}", bound.description());
            settings.transport_addresses = Some(es_rest::action::TransportAddresses {
                bound: bound.bound.clone(),
                publish: bound.publish.clone(),
                publish_address: bound.publish_address.clone(),
                host_name: bound.host_name.clone(),
                host_address: bound.host_address.clone(),
            });
            bound.listeners
        }
        Err(e) => {
            eprintln!("fatal exception while starting the node: {e}");
            std::process::exit(1);
        }
    };
    // the HTTP server: the test form's one socket, or bound from the
    // settings (AbstractHttpServerTransport.bindServer)
    let listeners = match &listen {
        Some(addr) => {
            settings.http_address = addr.clone();
            None
        }
        None => match es_rest::network::bind_server(&settings.http) {
            Ok(bound) => {
                eprintln!("  {}", bound.addresses.description());
                settings.http_address = bound.addresses.publish_address.clone();
                settings.http_addresses = Some(bound.addresses);
                Some(bound.listeners)
            }
            Err(e) => {
                eprintln!("fatal exception while starting the node: {e}");
                std::process::exit(1);
            }
        },
    };
    es_rest::thread_pool::install_node_processors(settings.processors);
    // Environment: the home and the config directory, with the data and
    // repository paths the server also reads files from
    match (&settings.home, config) {
        (Some(home), config) => {
            let data: Vec<PathBuf> = match args.first().map(String::as_str) {
                Some("--data") => args.get(1).map(PathBuf::from).into_iter().collect(),
                _ => Vec::new(),
            };
            let env = es_data::environment::Environment::new(home, config.as_deref(), &data, &settings.repo_dirs);
            eprintln!("  path.home [{}], config [{}]", env.home().display(), env.config_dir().display());
            es_data::environment::install(env);
        }
        (None, Some(_)) => {
            eprintln!("java.lang.IllegalStateException: path.home is not configured");
            std::process::exit(70);
        }
        (None, None) => {}
    }
    // the keystore of the config directory (BootstrapUtil.loadSecureSettings):
    // created when there is none, else decrypted - with the password read
    // from standard input when it has one - and upgraded; its secure
    // settings validated as the node's settings are
    if let Some(env) = es_data::environment::installed() {
        let password = || {
            eprint!("{}", es_data::keystore::PROMPT);
            let mut line = String::new();
            std::io::stdin().read_line(&mut line).map_err(|e| {
                es_data::keystore::KeystoreException {
                    error_type: "i_o_exception".into(),
                    reason: Some(e.to_string()),
                    cause: None,
                }
            })?;
            Ok(line.trim_end_matches(['\r', '\n']).to_string())
        };
        match es_data::keystore::KeyStore::bootstrap(env.config_dir(), password) {
            Ok(ks) => {
                // the settings this node does not serve fail its start (D-0134)
                if let Some(k) = es_data::keystore::unsupported_secure_settings(&ks).first() {
                    eprintln!("fatal exception while starting the node: {}", es_data::keystore::unsupported_message(k));
                    std::process::exit(1);
                }
            }
            Err(e) => {
                eprintln!("fatal exception while starting the node: {e}");
                std::process::exit(1);
            }
        }
    }
    // the plugins' start: the user agent parsers of the config directory
    if let Err(e) = es_rest::ingest_user_agent::install_registry() {
        eprintln!("fatal exception while starting the node: {e}");
        std::process::exit(1);
    }
    // PluginsLoader.loadPluginsBundles: <home>/plugins
    if let Some(home) = &settings.home {
        match es_rest::plugins::load(&home.join("plugins"), &es_rest::nodes_info::module_names()) {
            Ok(plugins) => {
                for p in &plugins {
                    eprintln!("  loaded plugin [{}]", p.descriptor.name);
                }
                es_rest::plugins::activate(plugins);
            }
            Err(e) => {
                eprintln!("fatal exception while starting the node: {e}");
                std::process::exit(1);
            }
        }
    }
    es_rest::action::install_breakers();
    es_rest::analysis_scripts::install();
    es_rest::similarity_scripts::install();
    es_rest::index_time_scripts::install();
    es_rest::percolator::install();
    es_index::indexing_pressure::install(settings.indexing_pressure);
    es_index::indexing_memory::install(settings.indexing_memory);
    eprintln!("  node.name [{}], cluster.name [{}]", settings.node_name, settings.cluster_name);
    let node = if args[0] == "--data" {
        let data = args.get(1).expect("--data <path.data>");
        let node = Node::from_data_path(std::path::Path::new(data), settings).expect("read cluster state");
        if let Some(indices) = &node.indices {
            eprintln!("  node id {}", indices.node_id());
            for idx in indices.all() {
                eprintln!("  index {} [{}] (writable)", idx.name(), idx.uuid());
            }
        }
        for (name, e) in &node.statics {
            eprintln!("  index {name} -> {} ({} shards, {} mapped fields, read-only)", e.dirs[0].display(), e.dirs.len(),
                e.kinds.as_ref().map(|k| k.len()).unwrap_or(0));
        }
        node
    } else {
        let mut indices = BTreeMap::new();
        for spec in &args {
            let (name, dir) = spec.split_once('=').expect("index spec must be name=dir");
            indices.insert(
                name.to_string(),
                IndexEntry {
                    dirs: vec![PathBuf::from(dir)],
                    kinds: None,
                    // no mapping: field infos only
                    dense_vectors: false,
                    synthetic_source: false,
                    number_of_shards: 1,
                    replicas: 0,
                    hidden: false,
                    // one shard: every routing value picks it
                    routing: Ok(es_index::routing::IndexRouting::for_new_index(1)),
                    uuid: "_na_".to_string(),
                    blocks: Vec::new(),
                    time_based: Err("it is served from a directory without a mapping".to_string()),
                    // no mapping: every field scores with the default
                    similarity: Ok(None),
                },
            );
        }
        // no data path: a node id of its own for this run
        let local = es_rest::local_node::LocalNode::new(es_index::uuids::random_base64_uuid(), &settings);
        Node { indices: None, statics: indices, settings, tasks: std::sync::Arc::new(es_rest::tasks::TaskManager::new(&local.id)), thread_pools: es_rest::action::node_thread_pools(), local, search_usage: Default::default(), ccs_usage: Default::default(), scrolls: Default::default(), pits: Default::default(), request_cache: es_rest::action::node_request_cache(), this: Default::default(), remote_clusters: es_rest::remote_clusters::service(), coordinator: Default::default(), health_info: Default::default() }
    };
    let node = Arc::new(node);
    if let Err(e) = es_transport::server::start(transport_listeners, es_rest::local_node::transport_context(&node)) {
        eprintln!("fatal exception while starting the node: {e}");
        std::process::exit(1);
    }
    // TransportService.doStart: the remote clusters of the settings
    // connect, waited for up to cluster.remote.initial_connect_timeout
    // (in the background here: the HTTP server is already bound)
    {
        let node = node.clone();
        std::thread::spawn(move || es_rest::remote_clusters::initialize(&node));
    }
    // the shards' recovery: search analyzers load their synonyms sets
    es_rest::synonyms::install(&node);
    // the primaries' periodic syncs reach their copies on other nodes
    es_rest::write_replication::install(&node);
    // the elected master's persistent tasks: the health node task
    es_rest::health_node::install(&node);
    // the node client its queries fetch documents with
    es_rest::node_client::install(&node);
    let handler: es_rest::http::Handler = Arc::new(move |req| node.handle(req));
    match (listeners, listen) {
        (Some(listeners), _) => serve_listeners(listeners, handler).expect("serve"),
        (None, Some(addr)) => {
            eprintln!("cz-node listening on {addr}");
            serve(&addr, handler).expect("serve");
        }
        (None, None) => unreachable!("a listen address or bound sockets"),
    }
}

/// `cz-node plugin <list|install|remove> [name ...] -Epath.home=<home>`:
/// the plugins of <home>/plugins. The plugins are compiled into the node;
/// installing one writes its descriptor, which the node reads at start.
fn plugin_command(args: Vec<String>) -> i32 {
    let mut home: Option<PathBuf> = std::env::var_os("ES_HOME").filter(|h| !h.is_empty()).map(PathBuf::from);
    let mut words = Vec::new();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let setting = match a.strip_prefix("-E") {
            Some("") => it.next(),
            Some(kv) => Some(kv.to_string()),
            None => {
                words.push(a);
                continue;
            }
        };
        match setting.as_deref().and_then(|kv| kv.split_once('=')) {
            Some(("path.home", v)) => home = Some(PathBuf::from(v)),
            _ => {
                eprintln!("ERROR: only -Epath.home=<home> is accepted by the plugin command");
                return 64; // ExitCodes.USAGE
            }
        }
    }
    let Some(home) = home else {
        eprintln!("ERROR: the plugin command needs the node's home: -Epath.home=<home> (or ES_HOME)");
        return 64;
    };
    let dir = es_data::environment::absolute_normalized(&home).join("plugins");
    let (command, names) = match words.split_first() {
        Some((c, rest)) => (c.as_str(), rest),
        None => ("", &[][..]),
    };
    let known = || es_rest::plugins::COMPILED_IN.iter().map(|p| p.name).collect::<Vec<_>>().join(", ");
    match command {
        "list" => {
            let mut found: Vec<String> = std::fs::read_dir(&dir)
                .map(|entries| {
                    entries
                        .flatten()
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .filter(|n| !n.starts_with('.'))
                        .collect()
                })
                .unwrap_or_default();
            found.sort();
            for name in found {
                println!("{name}");
            }
            0
        }
        "install" if !names.is_empty() => {
            for name in names {
                let Some(p) = es_rest::plugins::COMPILED_IN.iter().find(|p| p.name == name.as_str()) else {
                    eprintln!("ERROR: Unknown plugin {name}; the plugins of this node are: {}", known());
                    return 64;
                };
                let target = dir.join(name);
                if target.exists() {
                    eprintln!(
                        "ERROR: plugin directory [{}] already exists; if you need to update the plugin, uninstall it first using command 'remove {name}'",
                        target.display()
                    );
                    return 74; // ExitCodes.IO_ERROR
                }
                println!("-> Installing {name}");
                let written = std::fs::create_dir_all(&target).and_then(|()| {
                    std::fs::write(target.join(es_rest::plugins::INTERNAL_DESCRIPTOR_FILENAME), es_rest::plugins::descriptor_text(p))
                });
                if let Err(e) = written {
                    eprintln!("ERROR: {e}");
                    return 74;
                }
                println!("-> Installed {name}");
            }
            0
        }
        "remove" if !names.is_empty() => {
            for name in names {
                let target = dir.join(name);
                if !target.exists() {
                    eprintln!("ERROR: plugin [{name}] not found; run 'elasticsearch-plugin list' to get list of installed plugins");
                    return 65; // ExitCodes.DATA_ERROR
                }
                println!("-> removing [{name}]...");
                // the marker a failed removal leaves (checkForFailedPluginRemovals)
                let removing = dir.join(format!(".removing-{name}"));
                if let Err(e) = std::fs::rename(&target, &removing).and_then(|()| std::fs::remove_dir_all(&removing)) {
                    eprintln!("ERROR: {e}");
                    return 74;
                }
            }
            0
        }
        _ => {
            eprintln!("usage: cz-node plugin list|install <name>...|remove <name>... -Epath.home=<home>");
            eprintln!("the plugins of this node: {}", known());
            64
        }
    }
}
