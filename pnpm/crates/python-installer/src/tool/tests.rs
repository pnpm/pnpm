use super::{
    build_key,
    lock,
    tool_config,
};
use pnpm_config::Config;
use pnpm_pypi_tool::{
    LockedPypiTool,
    PypiPackage,
    PypiResolution,
    PypiWheel,
};
use pnpm_python_resolver::{
    Inputs,
    LockedSdist,
    Target,
};
use pretty_assertions::assert_eq;
use std::collections::BTreeMap;

const DIGEST: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
const INTEGRITY: &str = "sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=";

fn resolution() -> PypiResolution {
    let wheel = |name: &str, url: &str| {
        PypiWheel::new(name.to_string(), url.to_string(), INTEGRITY.parse().unwrap())
    };
    PypiResolution {
        python: "3.13".to_string(),
        environments: vec!["python_version == '3.13'".to_string()],
        packages: vec![
            PypiPackage {
                name: "fake-dep".to_string(),
                version: "2.0".to_string(),
                marker: Some("sys_platform == 'win32'".to_string()),
                wheels: vec![wheel(
                    "fake_dep-2.0-py3-none-any.whl",
                    "https://files.example.test/download?id=1",
                )],
            },
            PypiPackage {
                name: "fake-tool".to_string(),
                version: "1.0".to_string(),
                marker: None,
                wheels: vec![wheel(
                    "fake_tool-1.0-py3-none-any.whl",
                    "https://files.example.test/fake_tool-1.0-py3-none-any.whl",
                )],
            },
        ],
    }
}

fn inputs() -> Inputs {
    let target: Target = serde_json::from_value(serde_json::json!({
        "environment": {
            "implementation_name": "cpython",
            "implementation_version": "3.13.1",
            "os_name": "posix",
            "platform_machine": "x86_64",
            "platform_python_implementation": "CPython",
            "platform_release": "",
            "platform_system": "Linux",
            "platform_version": "",
            "python_full_version": "3.13.1",
            "python_version": "3.13",
            "sys_platform": "linux",
        },
        "tags": ["py3-none-any"],
    }))
    .unwrap();
    Inputs::new(&[], &target, "https://index.example.test/simple/".to_string())
}

#[test]
fn a_resolution_is_the_lockfile_its_environment_installs_from() {
    let resolution = resolution();
    assert_eq!(
        resolution.packages[0].wheels[0].name.as_deref(),
        Some("fake_dep-2.0-py3-none-any.whl"),
    );
    assert_eq!(resolution.packages[1].wheels[0].name, None);

    let lockfile = lock::lockfile(&resolution, inputs()).unwrap();

    assert_eq!(lockfile.environments, resolution.environments);
    let dep = &lockfile.packages[0];
    assert_eq!(dep.name.to_string(), "fake-dep");
    assert_eq!(dep.version.to_string(), "2.0");
    assert_eq!(dep.marker.as_deref(), Some("sys_platform == 'win32'"));
    assert_eq!(dep.wheels[0].name, "fake_dep-2.0-py3-none-any.whl");
    assert_eq!(dep.wheels[0].url, "https://files.example.test/download?id=1");
    assert_eq!(dep.wheels[0].hashes, BTreeMap::from([("sha256".to_string(), DIGEST.to_string())]));
    assert_eq!(lockfile.packages[1].wheels[0].name, "fake_tool-1.0-py3-none-any.whl");
}

#[test]
fn a_lockfile_that_builds_from_source_is_no_tool() {
    let mut lockfile = lock::lockfile(&resolution(), inputs()).unwrap();
    lockfile.packages[0].wheels.clear();
    lockfile.packages[0].sdist = Some(LockedSdist {
        name: "fake_dep-2.0.tar.gz".to_string(),
        url: "https://files.example.test/fake_dep-2.0.tar.gz".to_string(),
        hashes: BTreeMap::from([("sha256".to_string(), DIGEST.to_string())]),
    });
    let name = "fake-tool".parse().unwrap();
    let error = lock::locked_packages(&name, &lockfile).unwrap_err();
    assert!(error.to_string().contains("needs fake-dep 2.0 built from its source"), "{error}");
}

#[test]
fn a_lockfile_round_trips_through_the_resolution() {
    let resolution = resolution();
    let lockfile = lock::lockfile(&resolution, inputs()).unwrap();
    let name = "fake-tool".parse().unwrap();
    assert_eq!(lock::locked_packages(&name, &lockfile).unwrap(), resolution.packages);
}

#[test]
fn a_resolution_names_its_own_directory() {
    let resolution = resolution();
    let tool = LockedPypiTool { name: "fake-tool", version: "1.0", resolution: &resolution };
    let mut other = resolution.clone();
    other.python = "3.12".to_string();
    let other_tool = LockedPypiTool { name: "fake-tool", version: "1.0", resolution: &other };
    assert_eq!(build_key(tool).unwrap(), build_key(tool).unwrap());
    assert_ne!(build_key(tool).unwrap(), build_key(other_tool).unwrap());
}

#[test]
fn a_tool_is_configured_without_the_python_rules_of_the_workspace() {
    let plain: &'static Config = Config::default().leak();
    assert!(std::ptr::eq(tool_config(plain), plain));

    let mut config = Config::default();
    config.python.versions = vec!["3.12".to_string()];
    config.python.overrides = vec!["fake-dep==1".to_string()];
    config.python.constraints = vec!["fake-dep<2".to_string()];
    config.python.executable = Some("python3.12".to_string());
    let config: &'static Config = config.leak();

    let for_tools = tool_config(config);

    assert!(for_tools.python.versions.is_empty());
    assert!(for_tools.python.overrides.is_empty());
    assert!(for_tools.python.constraints.is_empty());
    assert_eq!(for_tools.python.executable.as_deref(), Some("python3.12"));
    assert!(std::ptr::eq(tool_config(config), for_tools), "one copy for each configuration");
}
