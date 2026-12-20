use super::{
    PypiDistribution,
    PypiEnvironment,
    PypiLockfileError,
    demote_removed_tools,
    record_environments,
};
use pnpm_lockfile::{
    Lockfile,
    PackageKey,
    PypiResolution,
};
use pretty_assertions::assert_eq;
use std::{
    collections::HashMap,
    path::Path,
};
use text_block_macros::text_block;

const INTEGRITY: &str = "sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=";

fn wheel(file_name: &str) -> PypiResolution {
    serde_json::from_value(serde_json::json!({
        "url": format!("https://files.example.test/{file_name}"),
        "integrity": INTEGRITY,
    }))
    .expect("a wheel")
}

fn distribution(name: &str, version: &str, wheels: &[&str]) -> PypiDistribution {
    PypiDistribution {
        name: name.to_string(),
        version: version.to_string(),
        wheels: wheels
            .iter()
            .copied()
            .map(wheel)
            .collect(),
    }
}

fn key(key: &str) -> PackageKey {
    key.parse().expect("a package key")
}

fn parse(text: &str) -> Lockfile {
    Lockfile::parse(text, Path::new("pnpm-lock.yaml"))
        .expect("parse the lockfile")
        .expect("a lockfile")
}

/// The lockfile as the dependency graph gives it: the tools alone.
fn tools_alone() -> Lockfile {
    parse(text_block! {
        "lockfileVersion: '9.0'"
        ""
        "importers:"
        ""
        "  .:"
        "    devDependencies:"
        "      fake-lint:"
        "        specifier: pypi:fake-lint"
        "        version: pypi:1.0"
        "      fake-venv:"
        "        specifier: pypi:fake-venv"
        "        version: pypi:2.0"
        ""
        "packages:"
        ""
        "  fake-lint@pypi:1.0:"
        "    resolution: {integrity: sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=, type: pypi, url: https://files.example.test/fake_lint-1.0-py3-none-any.whl}"
        "    engines: {python: '3.13'}"
        "    hasBin: true"
        ""
        "  fake-venv@pypi:2.0:"
        "    resolution: {integrity: sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=, type: pypi, url: https://files.example.test/fake_venv-2.0-py3-none-any.whl}"
        "    engines: {python: '3.12'}"
        "    hasBin: true"
        ""
        "snapshots:"
        ""
        "  fake-lint@pypi:1.0: {}"
        ""
        "  fake-venv@pypi:2.0: {}"
    })
}

/// `fake-lint` needs `fake-venv`, which is a tool itself, and both need
/// `fake-native`, on different interpreters.
fn resolved() -> HashMap<PackageKey, PypiEnvironment> {
    let lint = PypiEnvironment {
        python: "3.13".to_string(),
        distributions: vec![
            distribution("fake-lint", "1.0", &["fake_lint-1.0-py3-none-any.whl"]),
            distribution(
                "fake-native",
                "3.1",
                &["fake_native-3.1-cp313-cp313-manylinux_2_17_x86_64.whl"],
            ),
            distribution("fake-venv", "2.0", &["fake_venv-2.0-py3-none-any.whl"]),
        ],
    };
    let venv = PypiEnvironment {
        python: "3.12".to_string(),
        distributions: vec![
            distribution(
                "fake-native",
                "3.1",
                &["fake_native-3.1-cp312-cp312-manylinux_2_17_x86_64.whl"],
            ),
            distribution("fake-venv", "2.0", &["fake_venv-2.0-py3-none-any.whl"]),
        ],
    };
    HashMap::from([(key("fake-lint@pypi:1.0"), lint), (key("fake-venv@pypi:2.0"), venv)])
}

const RECORDED: &str = text_block! {
    "lockfileVersion: '9.0'"
    ""
    "importers:"
    ""
    "  .:"
    "    devDependencies:"
    "      fake-lint:"
    "        specifier: pypi:fake-lint"
    "        version: pypi:1.0"
    "      fake-venv:"
    "        specifier: pypi:fake-venv"
    "        version: pypi:2.0"
    ""
    "packages:"
    ""
    "  fake-lint@pypi:1.0:"
    "    resolution: {integrity: sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=, type: pypi, url: https://files.example.test/fake_lint-1.0-py3-none-any.whl}"
    "    engines: {python: '3.13'}"
    "    hasBin: true"
    ""
    "  fake-native@pypi:3.1:"
    "    resolution:"
    "      type: variations"
    "      variants:"
    "        - resolution: {integrity: sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=, type: pypi, url: https://files.example.test/fake_native-3.1-cp312-cp312-manylinux_2_17_x86_64.whl}"
    "          targets:"
    "            - cpu: x64"
    "              os: linux"
    "        - resolution: {integrity: sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=, type: pypi, url: https://files.example.test/fake_native-3.1-cp313-cp313-manylinux_2_17_x86_64.whl}"
    "          targets:"
    "            - cpu: x64"
    "              os: linux"
    ""
    "  fake-venv@pypi:2.0:"
    "    resolution: {integrity: sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=, type: pypi, url: https://files.example.test/fake_venv-2.0-py3-none-any.whl}"
    "    engines: {python: '3.12'}"
    "    hasBin: true"
    ""
    "snapshots:"
    ""
    "  fake-lint@pypi:1.0:"
    "    dependencies:"
    "      fake-native: pypi:3.1"
    "      fake-venv: pypi:2.0"
    ""
    "  fake-native@pypi:3.1: {}"
    ""
    "  fake-venv@pypi:2.0:"
    "    dependencies:"
    "      fake-native: pypi:3.1"
    ""
};

#[test]
fn resolved_environments_are_recorded_as_entries() {
    let mut lockfile = tools_alone();
    record_environments(&mut lockfile, &resolved(), None).expect("record the environments");
    assert_eq!(lockfile.to_yaml_string().expect("render the lockfile"), RECORDED);
}

#[test]
fn a_locked_environment_is_read_back() {
    let lockfile = parse(RECORDED);
    let tool = key("fake-lint@pypi:1.0");
    let environment = PypiEnvironment::of_locked(
        &tool,
        lockfile.packages.as_ref().expect("packages"),
        lockfile.snapshots
            .as_ref()
            .and_then(|snapshots| snapshots.get(&tool)),
    )
    .expect("read the environment");
    assert_eq!(environment.python, "3.13");
    let pinned = environment.distributions
        .iter()
        .map(|distribution| (distribution.name.as_str(), distribution.wheels.len()))
        .collect::<Vec<_>>();
    assert_eq!(pinned, [("fake-lint", 1), ("fake-native", 2), ("fake-venv", 1)]);
    assert_eq!(environment.tool_wheels("fake-lint", "1.0").len(), 1);
}

#[test]
fn a_tool_this_install_did_not_resolve_keeps_its_environment() {
    let prior = parse(RECORDED);
    let mut lockfile = tools_alone();
    record_environments(&mut lockfile, &HashMap::new(), Some(&prior))
        .expect("record the environments");
    assert_eq!(lockfile.to_yaml_string().expect("render the lockfile"), RECORDED);
}

#[test]
fn a_tool_without_a_recorded_environment_is_refused() {
    let mut lockfile = tools_alone();
    let error = record_environments(&mut lockfile, &HashMap::new(), None)
        .expect_err("no environment to record");
    assert!(matches!(error, PypiLockfileError::MissingEntry { .. }), "{error}");

    let mut without_python = parse(RECORDED);
    let tool = key("fake-lint@pypi:1.0");
    let packages = without_python.packages.as_mut().expect("packages");
    packages.get_mut(&tool).expect("the tool").engines = None;
    let error = PypiEnvironment::of_locked(&tool, packages, None).expect_err("no Python version");
    assert!(matches!(error, PypiLockfileError::MissingPython { .. }), "{error}");
}

#[test]
fn a_tool_the_importers_stopped_depending_on_is_a_distribution() {
    let mut lockfile = parse(RECORDED);
    let importer = lockfile.importers.get_mut(".").expect("the root importer");
    let venv = "fake-venv".parse().expect("a package name");
    importer.dev_dependencies
        .as_mut()
        .expect("devDependencies")
        .remove(&venv);

    demote_removed_tools(&mut lockfile);

    let venv = key("fake-venv@pypi:2.0");
    let snapshots = lockfile.snapshots.as_ref().expect("snapshots");
    assert!(snapshots[&venv].dependencies.is_none());
    assert!(snapshots[&key("fake-lint@pypi:1.0")].dependencies.is_some());
    let packages = lockfile.packages.as_ref().expect("packages");
    assert_eq!(packages[&venv].engines, None);
    assert_eq!(packages[&venv].has_bin, None);
    assert_eq!(packages[&venv].resolution, parse(RECORDED).packages.unwrap()[&venv].resolution);
    assert!(packages[&key("fake-lint@pypi:1.0")].engines.is_some());
}
