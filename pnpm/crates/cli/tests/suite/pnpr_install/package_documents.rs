//! Installs that read pnpr's own package document from a registry declared
//! `serverType: pnpr`, and what an undeclared pnpr gets instead.

use super::{
    configure_pnpr_auth,
    declare_pnpr_registries,
    pnpm_at,
    point_npmrc_registry_at,
    start_pnpr,
    start_pnpr_registry,
    start_pnpr_registry_with,
};
use crate::_utils::{
    append_workspace_yaml_key,
    lockfile_package_keys,
};
use assert_cmd::assert::{
    Assert,
    OutputAssertExt,
};
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    command_env::CommandTestExt,
};
use pnpr::Ecosystem;
use std::{
    fs,
    io::Write as _,
    path::Path,
};

/// A `.tgz` of `split-pkg@<version>`.
fn package_tarball(version: &str) -> Vec<u8> {
    let manifest = format!(r#"{{"name":"split-pkg","version":"{version}","main":"index.js"}}"#);
    let mut tar = tar::Builder::new(Vec::new());
    for (path, body) in [
        ("package/package.json", manifest.as_bytes()),
        ("package/index.js", b"module.exports = 1\n"),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_size(body.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        tar.append_data(&mut header, path, body).expect("append package file");
    }
    let tar = tar.into_inner().expect("finish package tar");
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gzip.write_all(&tar).expect("compress package tar");
    gzip.finish().expect("finish package tarball")
}

/// Only 1.0.0 is old enough for the default release age.
fn split_pkg_upstream() -> mockito::ServerGuard {
    let mut upstream = mockito::Server::new();
    let mut versions = serde_json::Map::new();
    for version in ["1.0.0", "1.1.0", "2.0.0"] {
        let path = format!("/split-pkg/-/split-pkg-{version}.tgz");
        let tarball = package_tarball(version);
        let integrity = ssri::IntegrityOpts::new()
            .algorithm(ssri::Algorithm::Sha512)
            .chain(&tarball)
            .result();
        upstream
            .mock("GET", path.as_str())
            .with_body(tarball)
            .create();
        versions.insert(
            version.to_string(),
            serde_json::json!({
                "name": "split-pkg",
                "version": version,
                "dist": {
                    "tarball": format!("{}{path}", upstream.url()),
                    "integrity": integrity.to_string(),
                },
            }),
        );
    }
    let now = pnpm_time::format_rfc3339(jiff::Timestamp::now());
    let packument = serde_json::json!({
        "name": "split-pkg",
        "dist-tags": { "latest": "2.0.0" },
        "time": {
            "1.0.0": "2025-01-01T00:00:00.000Z",
            "1.1.0": now,
            "2.0.0": now,
        },
        "versions": versions,
    });
    upstream
        .mock("GET", "/split-pkg")
        .with_body(packument.to_string())
        .create();
    upstream
}

/// Everything a command printed, on both streams.
fn printed_by(output: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    )
}

/// A project depending on `split-pkg@1.0.0` from `registry`.
fn project_on(registry: &str) -> CommandTempCwd<AddMockedRegistry> {
    let command = CommandTempCwd::init().add_mocked_registry();
    point_npmrc_registry_at(&command.npmrc_info.npmrc_path, registry);
    fs::write(
        command.workspace.join("package.json"),
        serde_json::json!({ "dependencies": { "split-pkg": "1.0.0" } }).to_string(),
    )
    .expect("write package.json");
    command
}

/// 1.0.0 is not a likely pick of a split document, so its manifest and
/// integrity come from its release record.
#[test]
fn a_version_left_out_of_a_split_document_is_read_from_its_release_record() {
    let upstream = split_pkg_upstream();
    let registry = start_pnpr_registry_with(&upstream.url(), Ecosystem::Npm, |config| {
        config.http.package_documents.split_threshold = 0;
    });
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = project_on(&registry);
    declare_pnpr_registries(&workspace, &[&registry]);

    pacquet
        .with_arg("install")
        .assert()
        .success();

    assert!(workspace.join("node_modules/split-pkg/index.js").exists());
    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read lockfile");
    assert!(lockfile.contains(r#""split-pkg@1.0.0":"#), "{lockfile}");
    assert!(lockfile.contains(r#""integrity": "sha512-"#), "{lockfile}");
    let cache_dir = &npmrc_info.cache_dir;
    // pnpr read the record before it verified the archive, so the record
    // could still gain facts about it, and pnpm does not keep it.
    assert!(
        !cache_dir.join("v12/metadata-pnpr-records").exists(),
        "the release record is not kept",
    );
    assert!(cache_dir.join("v12/metadata-pnpr").exists());
    drop((root, npmrc_info));
}

#[test]
fn an_undeclared_pnpr_installs_from_npms_documents_with_a_warning() {
    let upstream = split_pkg_upstream();
    let registry = start_pnpr_registry(&upstream.url(), Ecosystem::Npm);
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = project_on(&registry);

    let output = pacquet
        .with_arg("install")
        .assert()
        .success()
        .get_output()
        .clone();

    let printed = printed_by(&output);
    assert!(printed.contains("is a pnpr registry"), "{printed}");
    assert!(workspace.join("node_modules/split-pkg/index.js").exists());
    assert!(!npmrc_info.cache_dir.join("v12/metadata-pnpr").exists());
    drop((root, npmrc_info));
}

#[test]
fn a_minimum_release_age_longer_than_30_days_is_refused_for_a_pnpr_registry() {
    let upstream = split_pkg_upstream();
    let registry = start_pnpr_registry(&upstream.url(), Ecosystem::Npm);
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = project_on(&registry);
    declare_pnpr_registries(&workspace, &[&registry]);
    let workspace_yaml = workspace.join("pnpm-workspace.yaml");
    let mut yaml = fs::read_to_string(&workspace_yaml).expect("read pnpm-workspace.yaml");
    yaml.push_str("minimumReleaseAge: 43201\n");
    fs::write(&workspace_yaml, yaml).expect("write pnpm-workspace.yaml");

    let output = pacquet
        .with_arg("install")
        .assert()
        .failure()
        .get_output()
        .clone();

    let printed = printed_by(&output);
    assert!(printed.contains("ERR_PNPM_UNSUPPORTED_MINIMUM_RELEASE_AGE"), "{printed}");
    drop((root, npmrc_info));
}

fn install_range(workspace: &Path, range: &str, args: &[&str]) -> Assert {
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({"dependencies": {"split-pkg": range}}).to_string(),
    )
    .expect("write package.json");
    pnpm_at(workspace)
        .without_ambient_pnpm_config()
        .with_env("CI", "true")
        .with_env("PNPM_CONFIG_CI", "true")
        .with_args(["install", "--no-frozen-lockfile"])
        .with_args(args)
        .assert()
}

#[test]
fn default_release_age_selects_an_older_match_and_rejects_all_young_ranges_in_ci() {
    let upstream = split_pkg_upstream();
    let registry = format!("{}/", upstream.url());
    let (pnpr_url, token) = start_pnpr(&registry);
    for (args, code) in [
        (&[][..], "ERR_PNPM_NO_MATURE_MATCHING_VERSION"),
        (&["--pnpr-server", pnpr_url.as_str()][..], "ERR_PNPR_NO_MATURE_MATCHING_VERSION"),
    ] {
        for policy in [None, Some("1d"), Some("{min: 1d}")] {
            let project = project_on(&registry);
            let workspace = &project.workspace;
            configure_pnpr_auth(&project.npmrc_info.npmrc_path, &pnpr_url, &token);
            if let Some(policy) = policy {
                append_workspace_yaml_key(workspace, "agePolicy", policy);
            }
            let path = workspace.join("pnpm-workspace.yaml");
            let original = fs::read_to_string(&path).unwrap();
            let rejected = install_range(workspace, "^2", args).failure();
            let printed = printed_by(rejected.get_output());
            assert!(printed.contains(code), "{policy:?} {args:?}: {printed}");
            assert_eq!(fs::read_to_string(&path).unwrap(), original);
            assert!(!workspace.join("pnpm-lock.yaml").exists());

            install_range(workspace, "^1", args).success();
            assert_eq!(lockfile_package_keys(workspace), ["split-pkg@1.0.0"]);
            assert_eq!(fs::read_to_string(&path).unwrap(), original);
        }
    }
}

#[test]
fn warn_records_an_exclusion_but_a_zero_minimum_does_not() {
    let upstream = split_pkg_upstream();
    for policy in ["0", "{onFail: warn}", "{onFail: {noMatureVersion: warn}}"] {
        let project = project_on(&upstream.url());
        let workspace = &project.workspace;
        append_workspace_yaml_key(workspace, "agePolicy", policy);
        install_range(workspace, "^2", &[]).success();
        assert_eq!(lockfile_package_keys(workspace), ["split-pkg@2.0.0"]);
        let yaml = fs::read_to_string(workspace.join("pnpm-workspace.yaml")).unwrap();
        assert_eq!(yaml.contains("split-pkg@2.0.0"), policy != "0", "{yaml}");
    }
}
