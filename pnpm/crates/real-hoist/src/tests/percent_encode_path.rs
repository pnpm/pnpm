use super::{
    super::{
        HoistOpts,
        HoisterResult,
        hoist,
    },
    dep_key,
    empty_lockfile,
    percent_encode_path,
    pkg_name,
    resolved_dep,
    ver_peer,
};
use pnpm_lockfile::{
    Lockfile,
    ProjectSnapshot,
    ResolvedDependencyMap,
    SnapshotDepRef,
    SnapshotEntry,
};
use pretty_assertions::assert_eq;
use std::collections::HashMap;

#[test]
fn keeps_encode_uri_component_unreserved_characters() {
    assert_eq!(percent_encode_path("Az09-_.!~*'()"), "Az09-_.!~*'()");
}

#[test]
fn encodes_reserved_ascii() {
    assert_eq!(percent_encode_path("packages/a b@c#d"), "packages%2Fa%20b%40c%23d");
}

#[test]
fn encodes_non_ascii_as_utf8_bytes() {
    assert_eq!(percent_encode_path("feat/über"), "feat%2F%C3%BCber");
    assert_eq!(percent_encode_path("pkgs/日本"), "pkgs%2F%E6%97%A5%E6%9C%AC");
}

/// The root depends on `a@1.0.0` and `importer_id` on `a@2.0.0`, so the
/// importer's copy of `a` stays nested under it. The importer also
/// depends on `b`, which depends on `c`.
fn conflicting_importer_lockfile(importer_id: &str) -> Lockfile {
    let mut root_deps = ResolvedDependencyMap::new();
    root_deps.insert(pkg_name("a"), resolved_dep("1.0.0"));
    let mut importer_deps = ResolvedDependencyMap::new();
    importer_deps.insert(pkg_name("a"), resolved_dep("2.0.0"));
    importer_deps.insert(pkg_name("b"), resolved_dep("1.0.0"));
    let importers = HashMap::from([
        (
            Lockfile::ROOT_IMPORTER_KEY.to_string(),
            ProjectSnapshot { dependencies: Some(root_deps), ..ProjectSnapshot::default() },
        ),
        (
            importer_id.to_string(),
            ProjectSnapshot { dependencies: Some(importer_deps), ..ProjectSnapshot::default() },
        ),
    ]);
    let snapshots = HashMap::from([
        (dep_key("a", "1.0.0"), SnapshotEntry::default()),
        (dep_key("a", "2.0.0"), SnapshotEntry::default()),
        (
            dep_key("b", "1.0.0"),
            SnapshotEntry {
                dependencies: Some(HashMap::from([(
                    pkg_name("c"),
                    SnapshotDepRef::Plain(ver_peer("1.0.0")),
                )])),
                ..SnapshotEntry::default()
            },
        ),
        (dep_key("c", "1.0.0"), SnapshotEntry::default()),
    ]);
    Lockfile { importers, snapshots: Some(snapshots), ..empty_lockfile() }
}

/// Every directory below `node` as `path [references]`, with the
/// importer's encoded name replaced by `<importer>`.
fn layout(node: &HoisterResult, importer_name: &str, prefix: &str, out: &mut Vec<String>) {
    for child in node.dependencies.borrow().iter() {
        let name = if child.0.name == importer_name { "<importer>" } else { &child.0.name };
        let path = format!("{prefix}/{name}");
        let references: Vec<String> = child.0.references
            .borrow()
            .iter()
            .cloned()
            .collect();
        out.push(format!("{path} {references:?}"));
        layout(&child.0, importer_name, &path, out);
    }
}

fn hoisted_layout(importer_id: &str, opts: &HoistOpts) -> Vec<String> {
    let result = hoist(&conflicting_importer_lockfile(importer_id), opts).expect("hoist succeeds");
    let mut out = Vec::new();
    layout(&result, &percent_encode_path(importer_id), "", &mut out);
    out.sort();
    out
}

#[test]
fn non_ascii_importer_hoists_like_an_ascii_one() {
    let opts = HoistOpts::default();
    let ascii = hoisted_layout("packages/uber", &opts);
    let non_ascii = hoisted_layout("packages/über", &opts);
    assert_eq!(
        non_ascii,
        ascii
            .iter()
            .map(|line| line.replace("workspace:packages/uber", "workspace:packages/über"))
            .collect::<Vec<_>>(),
    );
}

#[test]
fn hoisting_limits_key_matches_a_non_ascii_importer_node() {
    let importer_id = "packages/über";
    let importer_name = percent_encode_path(importer_id);
    let opts = HoistOpts {
        hoisting_limits: [(
            format!("{importer_name}@workspace:{importer_id}"),
            ["b".to_string()].into(),
        )]
        .into(),
        ..HoistOpts::default()
    };

    let bordered = hoisted_layout(importer_id, &opts);
    let unbordered = hoisted_layout(importer_id, &HoistOpts::default());

    assert!(bordered.contains(&r#"/b/c ["c@1.0.0"]"#.to_string()), "{bordered:#?}");
    assert!(unbordered.contains(&r#"/c ["c@1.0.0"]"#.to_string()), "{unbordered:#?}");
}
