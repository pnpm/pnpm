use super::ProjectSnapshot;
use crate::ResolvedDependencySpec;
use pnpm_package_manifest::DependencyGroup;
use pretty_assertions::assert_eq;
use text_block_macros::text_block;

#[test]
fn ignores_a_legacy_importer_specifiers_map() {
    let snapshot: ProjectSnapshot = serde_saphyr::from_str("specifiers: {react: '*'}").unwrap();
    assert_eq!(snapshot.specifiers, None);
}

const YAML: &str = text_block! {
    "dependencies:"
    "  react:"
    "    specifier: ^17.0.2"
    "    version: 17.0.2"
    "  react-dom:"
    "    specifier: ^17.0.2"
    "    version: 17.0.2(react@17.0.2)"
    "optionalDependencies:"
    "  '@types/node':"
    "    specifier: ^18.7.19"
    "    version: 18.7.19"
    "devDependencies:"
    "  ts-node:"
    "    specifier: 10.9.1"
    "    version: 10.9.1(@types/node@18.7.19)(typescript@5.1.6)"
    "  typescript:"
    "    specifier: ^5.1.6"
    "    version: 5.1.6"
};

fn fixture_project_snapshot() -> ProjectSnapshot {
    serde_saphyr::from_str(YAML).unwrap()
}

#[test]
fn dependencies_by_groups() {
    use DependencyGroup::{
        Dev,
        Optional,
        Peer,
        Prod,
    };

    macro_rules! case {
        ($input:expr => $output:expr) => {{
            let groups = $input;
            eprintln!("CASE: {groups:?}");
            let mut received: Vec<_> = fixture_project_snapshot()
                .dependencies_by_groups(groups)
                .map(|(name, ResolvedDependencySpec { specifier, version })| {
                    (name.to_string(), specifier.to_string(), version.to_string())
                })
                .collect();
            received.sort(); // TODO: remove this line after switching to IndexMap
            let expected = $output.map(|(name, specifier, version): (&str, &str, &str)| {
                (name.to_string(), specifier.to_string(), version.to_string())
            });
            assert_eq!(received, expected);
        }};
    }

    case!([] => []);
    case!([Prod] => [
        ("react", "^17.0.2", "17.0.2"),
        ("react-dom", "^17.0.2", "17.0.2(react@17.0.2)"),
    ]);
    case!([Peer] => []);
    case!([Optional] => [
        ("@types/node", "^18.7.19", "18.7.19"),
    ]);
    case!([Dev] => [
        ("ts-node", "10.9.1", "10.9.1(@types/node@18.7.19)(typescript@5.1.6)"),
        ("typescript", "^5.1.6", "5.1.6"),
    ]);
    case!([Prod, Peer] => [
        ("react", "^17.0.2", "17.0.2"),
        ("react-dom", "^17.0.2", "17.0.2(react@17.0.2)"),
    ]);
    case!([Prod, Peer, Optional] => [
        ("@types/node", "^18.7.19", "18.7.19"),
        ("react", "^17.0.2", "17.0.2"),
        ("react-dom", "^17.0.2", "17.0.2(react@17.0.2)"),
    ]);
    case!([Prod, Peer, Optional, Dev] => [
        ("@types/node", "^18.7.19", "18.7.19"),
        ("react", "^17.0.2", "17.0.2"),
        ("react-dom", "^17.0.2", "17.0.2(react@17.0.2)"),
        ("ts-node", "10.9.1", "10.9.1(@types/node@18.7.19)(typescript@5.1.6)"),
        ("typescript", "^5.1.6", "5.1.6"),
    ]);
}

#[test]
fn the_recorded_publish_config_links_what_the_manifest_links() {
    let cases = [
        (serde_json::json!({}), None, None),
        (serde_json::json!({ "publishConfig": { "linkDirectory": false } }), None, None),
        (serde_json::json!({ "publishConfig": { "directory": 1 } }), None, None),
        (serde_json::json!({ "publishConfig": { "directory": "dist" } }), Some("dist"), None),
        (
            serde_json::json!({ "publishConfig": { "directory": "dist", "linkDirectory": true } }),
            Some("dist"),
            None,
        ),
        (
            serde_json::json!({ "publishConfig": { "directory": "dist", "linkDirectory": "no" } }),
            Some("dist"),
            None,
        ),
        (
            serde_json::json!({ "publishConfig": { "directory": "dist", "linkDirectory": false } }),
            Some("dist"),
            Some(false),
        ),
    ];
    for (manifest, publish_directory, link_directory) in cases {
        let recorded = ProjectSnapshot::recorded_publish_config(&manifest);
        assert_eq!(recorded, (publish_directory, link_directory), "{manifest}");
        let importer = ProjectSnapshot {
            publish_directory: recorded.0.map(str::to_owned),
            link_directory: recorded.1,
            ..ProjectSnapshot::default()
        };
        assert_eq!(pnpm_package_manifest::publish_directory(&manifest), publish_directory);
        assert_eq!(
            importer.linked_publish_directory(),
            pnpm_package_manifest::linked_publish_directory(&manifest),
            "{manifest}",
        );
        assert_eq!(
            importer.linked_publish_directory(),
            publish_directory.filter(|_| link_directory.is_none()),
            "{manifest}",
        );
    }
}
