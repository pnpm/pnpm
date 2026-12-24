//! `hoistingLimits` with `autoInstallPeers`: a peer that the directory
//! holding a hoist border provides is not repeated under the border.

use super::{
    super::{
        HoistOpts,
        HoisterResult,
        hoist,
    },
    child_of,
    dep_key,
    empty_lockfile,
    pkg_metadata_with_peer,
    pkg_name,
    resolved_dep,
    ver_peer,
};
use pnpm_lockfile::{
    Lockfile,
    ProjectSnapshot,
    SnapshotDepRef,
    SnapshotEntry,
};
use pretty_assertions::assert_eq;
use std::collections::{
    BTreeSet,
    HashMap,
};

const HOST: &str = "1.0.0(react@19.0.0)";
const LISTS: &str = "1.0.0(host@1.0.0(react@19.0.0))(react@19.0.0)";

fn project(dependencies: &[(&str, &str)]) -> ProjectSnapshot {
    let dependencies = dependencies
        .iter()
        .map(|&(name, version)| (pkg_name(name), resolved_dep(version)))
        .collect();
    ProjectSnapshot { dependencies: Some(dependencies), ..ProjectSnapshot::default() }
}

fn snapshot(dependencies: &[(&str, &str)]) -> SnapshotEntry {
    let dependencies = dependencies
        .iter()
        .map(|&(name, version)| (pkg_name(name), SnapshotDepRef::Plain(ver_peer(version))))
        .collect();
    SnapshotEntry { dependencies: Some(dependencies), ..SnapshotEntry::default() }
}

/// `host` takes `react` as a peer and depends on `lists`, which takes both
/// `host` and `react` as peers, as `react-native` and its lists package do.
fn lockfile(root: &[(&str, &str)], example: &[(&str, &str)]) -> Lockfile {
    let mut lists = pkg_metadata_with_peer("react");
    lists.peer_dependencies.get_or_insert_default().insert("host".to_string(), "*".to_string());
    Lockfile {
        importers: HashMap::from([
            (Lockfile::ROOT_IMPORTER_KEY.to_string(), project(root)),
            ("example".to_string(), project(example)),
        ]),
        packages: Some(HashMap::from([
            (dep_key("host", "1.0.0"), pkg_metadata_with_peer("react")),
            (dep_key("lists", "1.0.0"), lists),
        ])),
        snapshots: Some(HashMap::from([
            (dep_key("host", HOST), snapshot(&[("lists", LISTS), ("react", "19.0.0")])),
            (dep_key("lists", LISTS), snapshot(&[("host", HOST), ("react", "19.0.0")])),
            (dep_key("react", "18.0.0"), SnapshotEntry::default()),
            (dep_key("react", "19.0.0"), SnapshotEntry::default()),
        ])),
        ..empty_lockfile()
    }
}

/// The layout under the borders that `hoistingLimits: projects` gives a
/// root project with `root_dependencies`.
fn hoist_projects(lockfile: &Lockfile, root_dependencies: &[(&str, &str)]) -> HoisterResult {
    let borders: BTreeSet<String> = root_dependencies
        .iter()
        .map(|(name, _)| (*name).to_string())
        .chain(["example".to_string()])
        .collect();
    let mut opts = HoistOpts { auto_install_peers: true, ..HoistOpts::default() };
    opts.hoisting_limits.insert(".@".to_string(), borders);
    hoist(lockfile, &opts).unwrap()
}

fn child_names(node: &HoisterResult) -> BTreeSet<String> {
    node.dependencies
        .borrow()
        .iter()
        .map(|dep| dep.0.name.clone())
        .collect()
}

#[test]
fn a_peer_held_next_to_a_border_is_not_repeated_under_it() {
    let dependencies = [("host", HOST), ("react", "19.0.0")];
    let result = hoist_projects(&lockfile(&dependencies, &dependencies), &dependencies);

    let example = child_of(&result, "example");
    for project in [&result, &*example] {
        let host = child_of(project, "host");
        assert!(child_of(project, "react").references.borrow().contains("react@19.0.0"));
        assert!(!child_names(&host).contains("react"), "{result:#?}");
        let nested_lists = host.dependencies
            .borrow()
            .iter()
            .find(|dep| dep.0.name == "lists")
            .map(|dep| child_names(&dep.0));
        assert_eq!(nested_lists.unwrap_or_default(), BTreeSet::new());
    }
}

#[test]
fn an_auto_installed_peer_no_project_provides_stays_under_the_border() {
    for root in [vec![("host", HOST)], vec![("host", HOST), ("react", "18.0.0")]] {
        let result = hoist_projects(&lockfile(&root, &[]), &root);

        let host = child_of(&result, "host");
        assert!(child_of(&host, "react").references.borrow().contains("react@19.0.0"));
        assert_eq!(child_names(&child_of(&host, "lists")), BTreeSet::new(), "{result:#?}");
    }
}

/// The snapshot of `host` is the same in both projects, but only one of
/// them provides its peer.
#[test]
fn only_the_project_that_lacks_the_peer_nests_it() {
    let provides = [("host", HOST), ("react", "19.0.0")];
    let lacks = [("host", HOST)];
    for (root, example) in [(&provides[..], &lacks[..]), (&lacks[..], &provides[..])] {
        let result = hoist_projects(&lockfile(root, example), root);

        let example_node = child_of(&result, "example");
        for (node, dependencies) in [(&result, root), (&*example_node, example)] {
            let host = child_of(node, "host");
            let is_nested = child_names(&host).contains("react");
            assert_eq!(is_nested, dependencies.len() == 1, "{result:#?}");
        }
    }
}
