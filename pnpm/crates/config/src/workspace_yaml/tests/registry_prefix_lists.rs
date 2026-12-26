//! A registry's `prefix` written as a list, for a registry several
//! bare-specifier prefixes address.

use super::super::{
    LoadWorkspaceYamlError,
    WORKSPACE_MANIFEST_FILENAME,
    WorkspaceSettings,
    registries::RegistryDeclaration,
};
use std::fs;

use crate::{
    Ecosystem,
    registries,
};
use indexmap::IndexMap;

fn declaration(prefixes: &[&str]) -> RegistryDeclaration {
    RegistryDeclaration {
        prefixes: prefixes
            .iter()
            .copied()
            .map(str::to_owned)
            .collect(),
        ..RegistryDeclaration::default()
    }
}

fn load(manifest: &str) -> Result<WorkspaceSettings, LoadWorkspaceYamlError> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(WORKSPACE_MANIFEST_FILENAME), manifest).unwrap();
    WorkspaceSettings::load_at(dir.path()).map(|settings| settings.unwrap())
}

#[test]
fn every_prefix_in_the_list_routes_to_the_registry() {
    let settings =
        load("registries:\n  https://npm.corp.example/:\n    prefix: [work, zeta]\n").unwrap();
    let lookups = registries::into_lookups(settings.registries.unwrap());
    assert_eq!(
        lookups.registries_by_prefix,
        [
            ("work".to_owned(), "https://npm.corp.example/".to_owned()),
            ("zeta".to_owned(), "https://npm.corp.example/".to_owned()),
        ]
        .into(),
    );
}

#[test]
fn a_prefix_list_round_trips_through_the_lookups() {
    for prefixes in [["zeta", "work", "alpha"], ["alpha", "work", "zeta"]] {
        let entries =
            IndexMap::from([("https://npm.corp.example".to_owned(), declaration(&prefixes))]);
        registries::validate_declarations(entries.iter()).unwrap();
        let lookups = registries::declarations_into_lookups(entries);
        assert_eq!(lookups.registries_by_prefix.len(), 3);
        let rebuilt = registries::to_declarations(&lookups);
        assert_eq!(rebuilt["https://npm.corp.example"].prefixes, ["alpha", "work", "zeta"]);
        assert_eq!(
            registries::declarations_into_lookups(rebuilt).registries_by_prefix,
            lookups.registries_by_prefix,
        );
    }
}

#[test]
fn a_prefix_serializes_as_a_string_and_several_as_a_list() {
    assert_eq!(
        serde_json::to_value(declaration(&["work"])).unwrap(),
        serde_json::json!({"prefix": "work"}),
    );
    assert_eq!(
        serde_json::to_value(declaration(&["work", "zeta"])).unwrap(),
        serde_json::json!({"prefix": ["work", "zeta"]}),
    );
    assert_eq!(serde_json::to_value(declaration(&[])).unwrap(), serde_json::json!({}));
}

#[test]
fn a_prefix_repeated_in_one_list_or_across_registries_is_rejected() {
    let entries =
        IndexMap::from([("https://npm.corp.example/".to_owned(), declaration(&["zeta", "zeta"]))]);
    assert!(matches!(
        registries::validate_declarations(entries.iter()),
        Err(LoadWorkspaceYamlError::PrefixDeclaredTwice { .. }),
    ));
    let entries = IndexMap::from([
        ("https://npm.corp.example/".to_owned(), declaration(&["zeta", "work"])),
        ("https://other.example/".to_owned(), declaration(&["work"])),
    ]);
    assert!(matches!(
        registries::validate_declarations(entries.iter()),
        Err(LoadWorkspaceYamlError::PrefixDeclaredTwice { .. }),
    ));
}

#[test]
fn malformed_prefixes_are_rejected() {
    for prefix in [
        serde_json::json!(null),
        serde_json::json!([]),
        serde_json::json!(42),
        serde_json::json!([42]),
    ] {
        assert!(
            serde_json::from_value::<RegistryDeclaration>(serde_json::json!({"prefix": prefix}))
                .is_err(),
            "{prefix}",
        );
    }
}

#[test]
fn a_prefix_list_cannot_route_another_ecosystem() {
    let entries = IndexMap::from([(
        "https://cargo.corp.example/".to_owned(),
        RegistryDeclaration { ecosystem: Some(Ecosystem::Cargo), ..declaration(&["work", "zeta"]) },
    )]);
    assert!(registries::validate_declarations(entries.iter()).is_err());
}

#[test]
fn an_aliases_field_is_an_unknown_field() {
    let error =
        load("registries:\n  https://npm.corp.example/:\n    prefix: work\n    aliases: [zeta]\n")
            .unwrap_err();
    assert!(
        matches!(
            &error,
            LoadWorkspaceYamlError::UnknownRegistryDeclarationField { field, .. } if field == "aliases",
        ),
        "{error:?}",
    );
}
