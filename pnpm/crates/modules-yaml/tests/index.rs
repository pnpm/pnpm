//! Round-trip tests for reading and writing the `.modules.yaml`
//! manifest.
//!
//! Further `.modules.yaml` behavior-branch tests live in sibling files
//! (`real_fs.rs`, `fakes.rs`).

use indexmap::IndexMap;
use pipe_trait::Pipe;
use pnpm_modules_yaml::{
    HoistKind,
    Host,
    LayoutVersion,
    Modules,
    read_modules_manifest,
    write_modules_manifest,
};
use pretty_assertions::assert_eq;
use serde_json::{
    Value,
    json,
};
use std::{
    fs,
    path::Path,
};

fn manifest_from_json(value: Value) -> Modules {
    serde_json::from_value(value).expect("deserialize Modules fixture")
}

#[test]
fn write_modules_manifest_and_read_modules_manifest() {
    let temp_dir = tempfile::tempdir().expect("create temporary directory");
    let modules_dir = temp_dir.path();
    let modules_yaml = manifest_from_json(json!({
        "hoistedDependencies": {},
        "included": {
            "dependencies": true,
            "devDependencies": true,
            "optionalDependencies": true,
        },
        "ignoredBuilds": [],
        "layoutVersion": 6,
        "packageManager": "pnpm@2",
        "pendingBuilds": [],
        "publicHoistPattern": [],
        "prunedAtSeconds": 0,
        "registries": {
            "default": "https://registry.npmjs.org/",
        },
        "skipped": [],
        "storeDir": "/.pnpm-store",
        "virtualStoreDir": modules_dir.join(".pnpm"),
        "virtualStoreDirMaxLength": 120,
    }));

    write_modules_manifest::<Host>(modules_dir, modules_yaml.clone()).expect("write manifest");
    let actual = read_modules_manifest::<Host>(modules_dir).expect("read manifest");
    assert_eq!(actual, Some(modules_yaml));

    let raw: Value = modules_dir
        .join(".modules.yaml")
        .pipe(fs::read_to_string)
        .expect("read raw .modules.yaml")
        .pipe_as_ref(serde_json::from_str)
        .expect("parse raw .modules.yaml");
    let virtual_store_dir = raw
        .get("virtualStoreDir")
        .expect("virtualStoreDir is present")
        .as_str()
        .expect("virtualStoreDir is a string")
        .pipe(Path::new);
    assert_eq!(virtual_store_dir.is_absolute(), cfg!(windows));
}

#[test]
fn write_modules_manifest_creates_node_modules_directory() {
    let temp_dir = tempfile::tempdir().expect("create temporary directory");
    let modules_dir = temp_dir.path().join("node_modules");
    let modules_yaml = manifest_from_json(json!({
        "hoistedDependencies": {},
        "included": {
            "dependencies": true,
            "devDependencies": true,
            "optionalDependencies": true,
        },
        "ignoredBuilds": [],
        "layoutVersion": 6,
        "packageManager": "pnpm@2",
        "pendingBuilds": [],
        "publicHoistPattern": [],
        "prunedAtSeconds": 0,
        "registries": {
            "default": "https://registry.npmjs.org/",
        },
        "skipped": [],
        "storeDir": "/.pnpm-store",
        "virtualStoreDir": modules_dir.join(".pnpm"),
        "virtualStoreDirMaxLength": 120,
    }));

    write_modules_manifest::<Host>(&modules_dir, modules_yaml.clone()).expect("write manifest");
    let actual = read_modules_manifest::<Host>(&modules_dir).expect("read manifest");
    assert_eq!(actual, Some(modules_yaml));
}

#[test]
fn write_modules_manifest_preserves_hoisted_dependency_order() {
    let temp_dir = tempfile::tempdir().expect("create temporary directory");
    let modules_dir = temp_dir.path();
    let manifest = Modules {
        hoisted_dependencies: IndexMap::from([
            (
                "z@1.0.0".to_string(),
                IndexMap::from([
                    ("z-alias".to_string(), HoistKind::Private),
                    ("a-alias".to_string(), HoistKind::Private),
                ]),
            ),
            ("a@1.0.0".to_string(), IndexMap::from([("a".to_string(), HoistKind::Private)])),
        ]),
        virtual_store_dir: modules_dir
            .join(".pnpm")
            .display()
            .to_string(),
        ..Default::default()
    };

    write_modules_manifest::<Host>(modules_dir, manifest).expect("write manifest");
    let written = read_modules_manifest::<Host>(modules_dir)
        .expect("read manifest")
        .expect("manifest exists");

    assert_eq!(
        written.hoisted_dependencies
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        vec!["z@1.0.0", "a@1.0.0"],
    );
    assert_eq!(
        written.hoisted_dependencies["z@1.0.0"]
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        vec!["z-alias", "a-alias"],
    );
}

#[test]
fn write_and_read_manifest_with_long_dependency_path() {
    let temp_dir = tempfile::tempdir().expect("create temporary directory");
    let modules_dir = temp_dir.path();
    let dependency_path = format!("@scope/package@1.0.0({})", "p".repeat(1001));
    assert_eq!(dependency_path.len(), 1023);
    let manifest = Modules {
        hoisted_dependencies: IndexMap::from([(
            dependency_path,
            IndexMap::from([("@scope/package".to_string(), HoistKind::Private)]),
        )]),
        virtual_store_dir: modules_dir
            .join(".pnpm")
            .display()
            .to_string(),
        ..Default::default()
    };

    write_modules_manifest::<Host>(modules_dir, manifest.clone()).expect("write manifest");

    let actual = read_modules_manifest::<Host>(modules_dir)
        .expect("read manifest")
        .expect("manifest exists");
    assert_eq!(actual.hoisted_dependencies, manifest.hoisted_dependencies);
}

#[test]
fn duplicate_json_keys_resolve_to_the_last_value() {
    let temp_dir = tempfile::tempdir().expect("create temporary directory");
    let modules_dir = temp_dir.path();
    let dependency_path = format!("package@1.0.0({})", "p".repeat(1010));
    let content = format!(
        r#"{{"hoistedDependencies":{{"{dependency_path}":{{"package":"private"}},"{dependency_path}":{{"package":"public"}}}}}}"#,
    );
    fs::write(modules_dir.join(".modules.yaml"), content).expect("write manifest");

    let manifest = read_modules_manifest::<Host>(modules_dir)
        .expect("read manifest")
        .expect("manifest exists");
    assert_eq!(
        manifest.hoisted_dependencies,
        IndexMap::from([(
            dependency_path,
            IndexMap::from([("package".to_string(), HoistKind::Public)]),
        )]),
    );
}

#[test]
fn incompatible_layout_versions_read_as_no_layout_version() {
    let temp_dir = tempfile::tempdir().expect("create temporary directory");
    let modules_dir = temp_dir.path();
    for (recorded, expected) in [
        (json!(6), Some(LayoutVersion)),
        (json!(5), None),
        (json!(6.0), None),
        (json!(4), None),
        (json!(-1), None),
        (json!(5.5), None),
        (json!(4_294_967_296.0), None),
    ] {
        eprintln!("CASE: layoutVersion {recorded}");
        fs::write(
            modules_dir.join(".modules.yaml"),
            json!({ "layoutVersion": recorded }).to_string(),
        )
        .expect("write manifest");
        let manifest = read_modules_manifest::<Host>(modules_dir)
            .expect("read manifest")
            .expect("manifest exists");
        assert_eq!(manifest.layout_version, expected);
    }
}

#[test]
fn empty_manifest_requires_rebuild() {
    let modules_yaml = env!("CARGO_MANIFEST_DIR")
        .pipe(Path::new)
        .join("tests/fixtures/empty-modules-yaml")
        .pipe_as_ref(read_modules_manifest::<Host>)
        .unwrap_err();
    assert!(matches!(modules_yaml, pnpm_modules_yaml::ReadModulesError::Recreate { .. }));
}
