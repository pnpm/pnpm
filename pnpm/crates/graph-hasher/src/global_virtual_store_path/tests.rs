use super::{
    calc_global_virtual_store_path_with_subdeps,
    calc_graph_node_hash,
    calc_leaf_global_virtual_store_path,
    format_global_virtual_store_path,
    join_global_virtual_store_path,
};
use crate::{
    build_required_dep_paths,
    dep_state::DepsGraphNode,
};
use indexmap::IndexMap;
use std::{
    collections::{
        BTreeMap,
        HashMap,
        HashSet,
    },
    path::{
        MAIN_SEPARATOR,
        PathBuf,
    },
};

#[test]
fn format_prefixes_unscoped_with_at_slash() {
    assert_eq!(
        format_global_virtual_store_path("foo", "1.2.3", "deadbeef"),
        "@/foo/1.2.3/deadbeef",
    );
    assert_eq!(
        format_global_virtual_store_path("@scope/foo", "1.2.3", "deadbeef"),
        "@scope/foo/1.2.3/deadbeef",
    );
}

/// Guards the native-separator contract of
/// [`join_global_virtual_store_path`]: the tail it appends to `base`
/// must contain no `/` (which is what breaks the slot path on Windows).
#[test]
fn join_expands_suffix_into_native_components() {
    let rel = format_global_virtual_store_path("foo", "1.2.3", "deadbeef");
    let joined = join_global_virtual_store_path(PathBuf::from("base"), &rel);

    // The four suffix segments plus `base` become five components.
    assert_eq!(joined.components().count(), 5, "{joined:?}");

    // The portion appended after `base` must carry no `/` on any OS,
    // on Windows that would otherwise survive into the symlink syscall.
    let tail = joined.strip_prefix("base").unwrap();
    assert!(
        !tail.to_string_lossy().contains('/') || MAIN_SEPARATOR == '/',
        "tail {tail:?} still contains a forward slash",
    );
}

/// The GVS path is upstream's deduplication key: identical structure
/// and `full_pkg_id`s must produce the same hash.
#[test]
fn identical_leaves_hash_identically() {
    let mut graph: HashMap<String, DepsGraphNode<String>> = HashMap::new();
    graph.insert(
        "leaf@1.0.0".to_string(),
        DepsGraphNode { full_pkg_id: "leaf@1.0.0:sha512-x".to_string(), children: IndexMap::new() },
    );
    let mut cache_a = HashMap::new();
    let mut cache_b = HashMap::new();
    let first = calc_graph_node_hash(
        &graph,
        &mut cache_a,
        &"leaf@1.0.0".to_string(),
        Some("darwin-arm64-node20"),
        crate::BuildRequired { dep_paths: None, builds_run: true, env_hash: None },
        None,
    );
    let second = calc_graph_node_hash(
        &graph,
        &mut cache_b,
        &"leaf@1.0.0".to_string(),
        Some("darwin-arm64-node20"),
        crate::BuildRequired { dep_paths: None, builds_run: true, env_hash: None },
        None,
    );
    assert_eq!(first, second, "deterministic for same input");
    assert_eq!(first.len(), 64, "sha256 hex digest is 64 chars");
}

#[test]
fn engine_string_changes_hash() {
    let mut graph: HashMap<String, DepsGraphNode<String>> = HashMap::new();
    graph.insert(
        "leaf@1.0.0".to_string(),
        DepsGraphNode { full_pkg_id: "leaf@1.0.0:sha512-x".to_string(), children: IndexMap::new() },
    );
    let mut cache = HashMap::new();
    let with_engine = calc_graph_node_hash(
        &graph,
        &mut cache,
        &"leaf@1.0.0".to_string(),
        Some("darwin-arm64-node20"),
        crate::BuildRequired { dep_paths: None, builds_run: true, env_hash: None },
        None,
    );
    let mut cache_other = HashMap::new();
    let with_other_engine = calc_graph_node_hash(
        &graph,
        &mut cache_other,
        &"leaf@1.0.0".to_string(),
        Some("linux-x64-node22"),
        crate::BuildRequired { dep_paths: None, builds_run: true, env_hash: None },
        None,
    );
    let mut cache_null = HashMap::new();
    let with_null = calc_graph_node_hash(
        &graph,
        &mut cache_null,
        &"leaf@1.0.0".to_string(),
        None,
        crate::BuildRequired { dep_paths: None, builds_run: true, env_hash: None },
        None,
    );
    assert_ne!(with_engine, with_other_engine);
    assert_ne!(with_engine, with_null);
    assert_ne!(with_other_engine, with_null);
}

#[test]
fn engine_agnostic_when_subtree_has_no_builders() {
    let mut graph: HashMap<String, DepsGraphNode<String>> = HashMap::new();
    graph.insert(
        "pure-js@1.0.0".to_string(),
        DepsGraphNode {
            full_pkg_id: "pure-js@1.0.0:sha512-x".to_string(),
            children: IndexMap::new(),
        },
    );
    let build_required: HashSet<String> =
        std::iter::once("someone-else@1.0.0".to_string()).collect();
    let mut cache_a = HashMap::new();
    let darwin = calc_graph_node_hash(
        &graph,
        &mut cache_a,
        &"pure-js@1.0.0".to_string(),
        Some("darwin-arm64-node20"),
        crate::BuildRequired { dep_paths: Some(&build_required), builds_run: true, env_hash: None },
        None,
    );
    let mut cache_b = HashMap::new();
    let linux = calc_graph_node_hash(
        &graph,
        &mut cache_b,
        &"pure-js@1.0.0".to_string(),
        Some("linux-x64-node22"),
        crate::BuildRequired { dep_paths: Some(&build_required), builds_run: true, env_hash: None },
        None,
    );
    assert_eq!(
        darwin, linux,
        "pure-js subtree must hash engine-agnostically when build gating is enabled",
    );
}

#[test]
fn engine_included_when_self_in_built_set() {
    let mut graph: HashMap<String, DepsGraphNode<String>> = HashMap::new();
    graph.insert(
        "native@1.0.0".to_string(),
        DepsGraphNode {
            full_pkg_id: "native@1.0.0:sha512-n".to_string(),
            children: IndexMap::new(),
        },
    );
    let build_required: HashSet<String> = std::iter::once("native@1.0.0".to_string()).collect();
    let mut cache_a = HashMap::new();
    let darwin = calc_graph_node_hash(
        &graph,
        &mut cache_a,
        &"native@1.0.0".to_string(),
        Some("darwin-arm64-node20"),
        crate::BuildRequired { dep_paths: Some(&build_required), builds_run: true, env_hash: None },
        None,
    );
    let mut cache_b = HashMap::new();
    let linux = calc_graph_node_hash(
        &graph,
        &mut cache_b,
        &"native@1.0.0".to_string(),
        Some("linux-x64-node22"),
        crate::BuildRequired { dep_paths: Some(&build_required), builds_run: true, env_hash: None },
        None,
    );
    assert_ne!(darwin, linux, "builder must partition by engine string");
}

#[test]
fn engine_included_for_ancestor_of_builder() {
    let mut graph: HashMap<String, DepsGraphNode<String>> = HashMap::new();
    let mut root_children = IndexMap::new();
    root_children.insert("dep".to_string(), "native@1.0.0".to_string());
    graph.insert(
        "root@1.0.0".to_string(),
        DepsGraphNode { full_pkg_id: "root@1.0.0:sha512-r".to_string(), children: root_children },
    );
    graph.insert(
        "native@1.0.0".to_string(),
        DepsGraphNode {
            full_pkg_id: "native@1.0.0:sha512-n".to_string(),
            children: IndexMap::new(),
        },
    );
    let built: HashSet<String> = std::iter::once("native@1.0.0".to_string()).collect();
    let build_required = build_required_dep_paths(&graph, &built);
    let mut cache_a = HashMap::new();
    let darwin = calc_graph_node_hash(
        &graph,
        &mut cache_a,
        &"root@1.0.0".to_string(),
        Some("darwin-arm64-node20"),
        crate::BuildRequired { dep_paths: Some(&build_required), builds_run: true, env_hash: None },
        None,
    );
    let mut cache_b = HashMap::new();
    let linux = calc_graph_node_hash(
        &graph,
        &mut cache_b,
        &"root@1.0.0".to_string(),
        Some("linux-x64-node22"),
        crate::BuildRequired { dep_paths: Some(&build_required), builds_run: true, env_hash: None },
        None,
    );
    assert_ne!(darwin, linux, "ancestor of a builder must partition by engine string");
}

#[test]
fn engine_included_for_every_cycle_member_that_reaches_builder() {
    let cycle_a = "a@1.0.0".to_string();
    let cycle_b = "b@1.0.0".to_string();
    let builder = "builder@1.0.0".to_string();
    let pure_js = "pure-js@1.0.0".to_string();
    let graph = HashMap::from([
        (
            cycle_a.clone(),
            DepsGraphNode {
                full_pkg_id: "a@1.0.0:sha512-a".to_string(),
                children: IndexMap::from([
                    ("b".to_string(), cycle_b.clone()),
                    ("builder".to_string(), builder.clone()),
                ]),
            },
        ),
        (
            cycle_b.clone(),
            DepsGraphNode {
                full_pkg_id: "b@1.0.0:sha512-b".to_string(),
                children: IndexMap::from([("a".to_string(), cycle_a.clone())]),
            },
        ),
        (
            builder.clone(),
            DepsGraphNode {
                full_pkg_id: "builder@1.0.0:sha512-builder".to_string(),
                children: IndexMap::new(),
            },
        ),
        (
            pure_js.clone(),
            DepsGraphNode {
                full_pkg_id: "pure-js@1.0.0:sha512-pure".to_string(),
                children: IndexMap::new(),
            },
        ),
    ]);
    let built = HashSet::from([builder]);
    let build_required = build_required_dep_paths(&graph, &built);

    let hashes_for = |engine, dep_paths: [&String; 3]| {
        let mut dep_state_cache = HashMap::new();
        dep_paths.map(|dep_path| {
            calc_graph_node_hash(
                &graph,
                &mut dep_state_cache,
                dep_path,
                Some(engine),
                crate::BuildRequired {
                    dep_paths: Some(&build_required),
                    builds_run: true,
                    env_hash: None,
                },
                None,
            )
        })
    };

    let darwin = hashes_for("darwin-arm64-node20", [&cycle_a, &cycle_b, &pure_js]);
    let linux = hashes_for("linux-x64-node22", [&cycle_a, &cycle_b, &pure_js]);
    let darwin_reverse = hashes_for("darwin-arm64-node20", [&cycle_b, &cycle_a, &pure_js]);
    let linux_reverse = hashes_for("linux-x64-node22", [&cycle_b, &cycle_a, &pure_js]);

    assert_ne!(darwin[0], linux[0], "first cycle member must partition by engine string");
    assert_ne!(darwin[1], linux[1], "second cycle member must partition by engine string");
    assert_eq!(darwin[2], linux[2], "disconnected pure-JS package stays engine-agnostic");
    assert_ne!(
        darwin_reverse[0], linux_reverse[0],
        "second cycle member must partition by engine string when visited first",
    );
    assert_ne!(
        darwin_reverse[1], linux_reverse[1],
        "first cycle member must partition by engine string when visited second",
    );
    assert_eq!(
        darwin_reverse[2], linux_reverse[2],
        "disconnected pure-JS package stays engine-agnostic in reverse order",
    );
}

#[test]
fn no_build_required_set_disables_gating() {
    let mut graph: HashMap<String, DepsGraphNode<String>> = HashMap::new();
    graph.insert(
        "pure-js@1.0.0".to_string(),
        DepsGraphNode {
            full_pkg_id: "pure-js@1.0.0:sha512-x".to_string(),
            children: IndexMap::new(),
        },
    );
    let mut cache_a = HashMap::new();
    let darwin = calc_graph_node_hash(
        &graph,
        &mut cache_a,
        &"pure-js@1.0.0".to_string(),
        Some("darwin-arm64-node20"),
        crate::BuildRequired { dep_paths: None, builds_run: true, env_hash: None },
        None,
    );
    let mut cache_b = HashMap::new();
    let linux = calc_graph_node_hash(
        &graph,
        &mut cache_b,
        &"pure-js@1.0.0".to_string(),
        Some("linux-x64-node22"),
        crate::BuildRequired { dep_paths: None, builds_run: true, env_hash: None },
        None,
    );
    assert_ne!(darwin, linux, "without build gating, engine is always part of the hash");
}

#[test]
fn different_children_change_hash() {
    let mut graph: HashMap<String, DepsGraphNode<String>> = HashMap::new();
    graph.insert(
        "leaf@1.0.0".to_string(),
        DepsGraphNode { full_pkg_id: "leaf@1.0.0:sha512-x".to_string(), children: IndexMap::new() },
    );
    let mut root_a_children = IndexMap::new();
    root_a_children.insert("a".to_string(), "leaf@1.0.0".to_string());
    graph.insert(
        "root@1.0.0(a)".to_string(),
        DepsGraphNode { full_pkg_id: "root@1.0.0:sha512-r".to_string(), children: root_a_children },
    );
    graph.insert(
        "root@1.0.0(b)".to_string(),
        DepsGraphNode { full_pkg_id: "root@1.0.0:sha512-r".to_string(), children: IndexMap::new() },
    );
    let mut cache_a = HashMap::new();
    let with_dep = calc_graph_node_hash(
        &graph,
        &mut cache_a,
        &"root@1.0.0(a)".to_string(),
        Some("darwin-arm64-node20"),
        crate::BuildRequired { dep_paths: None, builds_run: true, env_hash: None },
        None,
    );
    let mut cache_b = HashMap::new();
    let without_dep = calc_graph_node_hash(
        &graph,
        &mut cache_b,
        &"root@1.0.0(b)".to_string(),
        Some("darwin-arm64-node20"),
        crate::BuildRequired { dep_paths: None, builds_run: true, env_hash: None },
        None,
    );
    assert_ne!(with_dep, without_dep, "same root, different children must not collide on GVS hash");
}

#[test]
fn leaf_matches_single_node_graph_hash() {
    let full = "leaf@1.0.0:sha512-x";
    let mut graph: HashMap<String, DepsGraphNode<String>> = HashMap::new();
    graph.insert(
        "leaf@1.0.0".to_string(),
        DepsGraphNode { full_pkg_id: full.to_string(), children: IndexMap::new() },
    );
    let mut cache = HashMap::new();
    let digest = calc_graph_node_hash(
        &graph,
        &mut cache,
        &"leaf@1.0.0".to_string(),
        None,
        crate::BuildRequired { dep_paths: None, builds_run: true, env_hash: None },
        None,
    );
    assert_eq!(
        calc_leaf_global_virtual_store_path(full, "leaf", "1.0.0"),
        format_global_virtual_store_path("leaf", "1.0.0", &digest),
    );
}

#[test]
fn with_empty_subdeps_equals_leaf() {
    let full = "@scope/cfg@2.0.0:sha512-y";
    assert_eq!(
        calc_global_virtual_store_path_with_subdeps(full, "@scope/cfg", "2.0.0", &BTreeMap::new()),
        calc_leaf_global_virtual_store_path(full, "@scope/cfg", "2.0.0"),
    );
}

#[test]
fn subdeps_partition_the_hash() {
    let parent = "cfg@1.0.0:sha512-p";
    let none =
        calc_global_virtual_store_path_with_subdeps(parent, "cfg", "1.0.0", &BTreeMap::new());

    let mut one = BTreeMap::new();
    one.insert("sub".to_string(), "sub@1.0.0:sha512-a".to_string());
    let with_sub = calc_global_virtual_store_path_with_subdeps(parent, "cfg", "1.0.0", &one);

    let mut other = BTreeMap::new();
    other.insert("sub".to_string(), "sub@1.0.1:sha512-b".to_string());
    let with_other_sub =
        calc_global_virtual_store_path_with_subdeps(parent, "cfg", "1.0.0", &other);

    assert_ne!(none, with_sub, "adding a subdep must change the parent hash");
    assert_ne!(with_sub, with_other_sub, "changing a subdep id must change the parent hash");
    assert_eq!(with_sub.matches('/').count(), 3, "path stays at <prefix>name/version/hash depth");
}

/// The slot hash names a directory in a shared store, so the payload
/// [`calc_graph_node_hash`] hashes is a layout contract. It writes the
/// object-hash bytestream itself rather than building the
/// `serde_json` value; this pins the two to the same output, with and
/// without the optional `project` key.
#[test]
fn graph_node_hash_matches_the_object_hash_of_the_value_it_models() {
    let mut children = IndexMap::new();
    children.insert("leaf".to_string(), "leaf".to_string());
    let graph: HashMap<String, DepsGraphNode<String>> = HashMap::from([
        (
            "root".to_string(),
            DepsGraphNode { full_pkg_id: "root@1.0.0:sha512-root".to_string(), children },
        ),
        (
            "leaf".to_string(),
            DepsGraphNode {
                full_pkg_id: "leaf@1.0.0:sha512-leaf".to_string(),
                children: IndexMap::new(),
            },
        ),
    ]);

    for (engine, project) in [
        (Some("darwin;arm64;node20"), None),
        (Some("darwin;arm64;node20"), Some("/workspace/app")),
        (None, Some("/workspace/app")),
    ] {
        let mut cache = HashMap::new();
        let actual = calc_graph_node_hash(
            &graph,
            &mut cache,
            &"root".to_string(),
            engine,
            crate::BuildRequired { dep_paths: None, builds_run: true, env_hash: None },
            project,
        );

        let mut reference_cache = HashMap::new();
        let deps_hash = crate::dep_state::calc_dep_graph_hash(
            &graph,
            &mut reference_cache,
            &"root".to_string(),
        );
        let engine_value = match engine {
            Some(engine) => serde_json::Value::String(engine.to_owned()),
            None => serde_json::Value::Null,
        };
        let payload = match project {
            None => serde_json::json!({ "engine": engine_value, "deps": deps_hash }),
            Some(project) => {
                serde_json::json!({ "engine": engine_value, "deps": deps_hash, "project": project })
            }
        };
        let expected = crate::hash_object_without_sorting(&payload, crate::HashEncoding::Hex);
        assert_eq!(actual, expected, "graph-node hash diverged for {engine:?} / {project:?}");
    }
}

#[test]
fn a_built_slot_hashes_the_built_field() {
    let graph: HashMap<String, DepsGraphNode<String>> = HashMap::from([(
        "native".to_string(),
        DepsGraphNode {
            full_pkg_id: "native@1.0.0:sha512-native".to_string(),
            children: IndexMap::new(),
        },
    )]);
    let built = HashSet::from(["native".to_string()]);
    let deps_hash =
        crate::dep_state::calc_dep_graph_hash(&graph, &mut HashMap::new(), &"native".to_string());

    for project in [None, Some("/workspace/app")] {
        let actual = calc_graph_node_hash(
            &graph,
            &mut HashMap::new(),
            &"native".to_string(),
            Some("linux-x64-node22"),
            crate::BuildRequired { dep_paths: Some(&built), builds_run: true, env_hash: None },
            project,
        );
        let mut payload = serde_json::json!({
            "engine": "linux-x64-node22",
            "deps": deps_hash,
            "built": true,
        });
        if let Some(project) = project {
            payload["project"] = serde_json::Value::String(project.to_owned());
        }
        let expected = crate::hash_object_without_sorting(&payload, crate::HashEncoding::Hex);
        assert_eq!(actual, expected, "built-slot hash diverged for {project:?}");
    }

    let unbuilt = calc_graph_node_hash(
        &graph,
        &mut HashMap::new(),
        &"native".to_string(),
        Some("linux-x64-node22"),
        crate::BuildRequired { dep_paths: Some(&built), builds_run: false, env_hash: None },
        None,
    );
    let pristine = crate::hash_object_without_sorting(
        &serde_json::json!({ "engine": "linux-x64-node22", "deps": deps_hash }),
        crate::HashEncoding::Hex,
    );
    assert_eq!(unbuilt, pristine, "an install that runs no build leaves the built field out");
}

/// The env hash reaches only the slots that hash their engine, and a
/// slot without one hashes exactly as before.
#[test]
fn env_hash_changes_only_build_required_slots() {
    let mut graph: HashMap<String, DepsGraphNode<String>> = HashMap::new();
    graph.insert(
        "built@1.0.0".to_string(),
        DepsGraphNode {
            full_pkg_id: "built@1.0.0:sha512-b".to_string(),
            children: IndexMap::new(),
        },
    );
    graph.insert(
        "pure@1.0.0".to_string(),
        DepsGraphNode { full_pkg_id: "pure@1.0.0:sha512-p".to_string(), children: IndexMap::new() },
    );
    let built: HashSet<String> = ["built@1.0.0".to_string()].into();
    let hash = |dep_path: &str, env_hash: Option<&str>| {
        calc_graph_node_hash(
            &graph,
            &mut HashMap::new(),
            &dep_path.to_string(),
            Some("linux;x64;node22"),
            crate::BuildRequired { dep_paths: Some(&built), builds_run: true, env_hash },
            None,
        )
    };
    assert_ne!(hash("built@1.0.0", None), hash("built@1.0.0", Some("envhash")));
    assert_eq!(hash("pure@1.0.0", None), hash("pure@1.0.0", Some("envhash")));
}
