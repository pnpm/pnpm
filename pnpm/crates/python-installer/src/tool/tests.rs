use super::{
    build_key,
    lock,
    tool_config,
};
use pnpm_config::Config;
use pnpm_pypi_tool::{
    LockedPypiTool,
    PypiDistribution,
    PypiEnvironment,
    PypiResolution,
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
const LINUX_WHEEL: &str = "fake_native-3.1-cp313-cp313-manylinux_2_17_x86_64.whl";
const WINDOWS_WHEEL: &str = "fake_native-3.1-cp313-cp313-win_amd64.whl";

fn wheel(name: &str) -> PypiResolution {
    let url = format!("https://files.example.test/{name}");
    PypiResolution::new(name.to_string(), url, INTEGRITY.parse().unwrap())
}

fn distribution(name: &str, version: &str, wheels: Vec<PypiResolution>) -> PypiDistribution {
    PypiDistribution { name: name.to_string(), version: version.to_string(), wheels }
}

/// A tool locked for Linux and Windows. `fake-windows` is for Windows
/// alone.
fn environment() -> PypiEnvironment {
    let unnamed = PypiResolution::new(
        "fake_dep-2.0-py3-none-any.whl".to_string(),
        "https://files.example.test/download?id=1".to_string(),
        INTEGRITY.parse().unwrap(),
    );
    PypiEnvironment {
        python: "3.13".to_string(),
        distributions: vec![
            distribution("fake-dep", "2.0", vec![unnamed]),
            distribution("fake-native", "3.1", vec![wheel(LINUX_WHEEL), wheel(WINDOWS_WHEEL)]),
            distribution("fake-tool", "1.0", vec![wheel("fake_tool-1.0-py3-none-any.whl")]),
            distribution(
                "fake-windows",
                "0.4",
                vec![wheel("fake_windows-0.4-cp313-cp313-win_amd64.whl")],
            ),
        ],
    }
}

fn target(sys_platform: &str, tag: &str) -> Target {
    serde_json::from_value(serde_json::json!({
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
            "sys_platform": sys_platform,
        },
        "tags": [tag, "py3-none-any"],
    }))
    .unwrap()
}

fn linux() -> Target {
    target("linux", "cp313-cp313-manylinux_2_17_x86_64")
}

fn inputs() -> Inputs {
    Inputs::new(&[], &linux(), "https://index.example.test/simple/".to_string())
}

fn locked_names(lockfile: &pnpm_python_resolver::Lockfile) -> Vec<String> {
    lockfile.packages
        .iter()
        .map(|package| package.name.to_string())
        .collect()
}

#[test]
fn a_target_installs_from_the_distributions_that_pin_a_wheel_for_it() {
    let environment = environment();
    assert_eq!(
        environment.distributions[0].wheels[0].name.as_deref(),
        Some("fake_dep-2.0-py3-none-any.whl"),
    );
    assert_eq!(environment.distributions[2].wheels[0].name, None);

    let lockfile = lock::lockfile(&environment, inputs(), &linux()).unwrap();

    assert_eq!(locked_names(&lockfile), ["fake-dep", "fake-native", "fake-tool"]);
    let dep = &lockfile.packages[0];
    assert_eq!(dep.version.to_string(), "2.0");
    assert_eq!(dep.marker, None);
    assert_eq!(dep.wheels[0].name, "fake_dep-2.0-py3-none-any.whl");
    assert_eq!(dep.wheels[0].url, "https://files.example.test/download?id=1");
    assert_eq!(dep.wheels[0].hashes, BTreeMap::from([("sha256".to_string(), DIGEST.to_string())]));
    let native = lockfile.packages[1].wheels
        .iter()
        .map(|wheel| wheel.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(native, [LINUX_WHEEL, WINDOWS_WHEEL]);

    let windows = target("win32", "cp313-cp313-win_amd64");
    let lockfile = lock::lockfile(&environment, inputs(), &windows).unwrap();
    assert_eq!(locked_names(&lockfile), ["fake-dep", "fake-native", "fake-tool", "fake-windows"]);
}

#[test]
fn a_lockfile_that_builds_from_source_is_no_tool() {
    let mut lockfile = lock::lockfile(&environment(), inputs(), &linux()).unwrap();
    lockfile.packages[0].wheels.clear();
    lockfile.packages[0].sdist = Some(LockedSdist {
        name: "fake_dep-2.0.tar.gz".to_string(),
        url: "https://files.example.test/fake_dep-2.0.tar.gz".to_string(),
        hashes: BTreeMap::from([("sha256".to_string(), DIGEST.to_string())]),
    });
    let name = "fake-tool".parse().unwrap();
    let error = lock::resolved_tool(&name, "3.13".to_string(), &lockfile).unwrap_err();
    assert!(error.to_string().contains("needs fake-dep 2.0 built from its source"), "{error}");
}

#[test]
fn a_lockfile_that_installs_two_releases_of_a_distribution_is_no_tool() {
    let mut environment = environment();
    let older = distribution("fake-dep", "1.9", vec![wheel("fake_dep-1.9-py3-none-any.whl")]);
    environment.distributions.push(older);
    let lockfile = lock::lockfile(&environment, inputs(), &linux()).unwrap();
    let name = "fake-tool".parse().unwrap();
    let error = lock::resolved_tool(&name, "3.13".to_string(), &lockfile).unwrap_err();
    assert!(error.to_string().contains("needs fake-dep at 2.0"), "{error}");
}

#[test]
fn a_lockfile_round_trips_through_the_environment() {
    let environment = environment();
    let windows = target("win32", "cp313-cp313-win_amd64");
    let lockfile = lock::lockfile(&environment, inputs(), &windows).unwrap();
    let name = "fake-tool".parse().unwrap();
    let resolved = lock::resolved_tool(&name, "3.13".to_string(), &lockfile).unwrap();
    assert_eq!(resolved.version, "1.0");
    assert_eq!(resolved.environment, environment);
}

#[test]
fn an_environment_names_its_own_directory() {
    let environment = environment();
    let tool = LockedPypiTool { name: "fake-tool", version: "1.0", environment: &environment };
    let mut other_python = environment.clone();
    other_python.python = "3.12".to_string();
    let mut other_release = environment.clone();
    other_release.distributions[0].version = "2.1".to_string();
    // Another tool that takes the same release pins its wheels there too.
    let mut more_wheels = environment.clone();
    more_wheels.distributions[1].wheels.push(wheel("fake_native-3.1-cp312-cp312-win_amd64.whl"));
    let key = |environment: &PypiEnvironment| {
        build_key(LockedPypiTool { name: "fake-tool", version: "1.0", environment })
    };
    assert_eq!(build_key(tool), key(&more_wheels));
    assert_ne!(build_key(tool), key(&other_python));
    assert_ne!(build_key(tool), key(&other_release));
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
