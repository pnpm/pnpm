use super::{
    PackageDocument,
    newest,
};
use crate::catalog::Failure;
use pretty_assertions::assert_eq;

const LINUX: &str = "x86_64-linux";
const ARM_LINUX: &str = "aarch64-linux";

/// A catalog document of releases, each given as its version, the time it
/// was last updated at, and the systems it has a build for. A system that
/// ends in `?` is listed without store paths. The nixpkgs revision of a build
/// is `<version> at <system>`, followed by the time when there is one.
fn document(releases: &[(&str, &str, &[&str])]) -> PackageDocument {
    let releases: Vec<String> = releases
        .iter()
        .map(|(version, last_updated, systems)| {
            let revision = format!("{version} at {{system}} {last_updated}");
            let platforms: Vec<String> = systems
                .iter()
                .map(|system| platform(version, system, &revision))
                .collect();
            format!(
                r#"{{"version":"{version}","last_updated":"{last_updated}","platforms":[{}]}}"#,
                platforms.join(","),
            )
        })
        .collect();
    serde_json::from_str(&format!(r#"{{"name":"tool","releases":[{}]}}"#, releases.join(",")))
        .expect("parse the document")
}

fn platform(version: &str, system: &str, revision: &str) -> String {
    let path = format!("/nix/store/{}-tool-{version}", "0".repeat(32));
    let (system, outputs) = system
        .strip_suffix('?')
        .map(|system| (system, "null".to_string()))
        .unwrap_or_else(|| {
            (system, format!(r#"[{{"name":"out","path":"{path}","default":true}}]"#))
        });
    let revision = revision.replace("{system}", system);
    format!(
        r#"{{"system":"{system}","attribute_path":"tool","commit_hash":"{}","outputs":{outputs}}}"#,
        revision.trim_end(),
    )
}

/// The version and nixpkgs revision of each system that `specifier` resolves
/// to in `releases`.
fn resolved(
    releases: &[(&str, &str, &[&str])],
    specifier: &str,
    systems: &[&str],
) -> Option<(String, Vec<String>)> {
    let systems: Vec<String> = systems
        .iter()
        .map(ToString::to_string)
        .collect();
    let package = newest(&document(releases).releases, specifier, &systems).ok()?;
    let revisions = package.systems
        .into_values()
        .map(|system| system.nixpkgs)
        .collect();
    Some((package.version, revisions))
}

fn version(releases: &[(&str, &str, &[&str])], specifier: &str) -> Option<String> {
    resolved(releases, specifier, &[LINUX]).map(|(version, _)| version)
}

#[test]
fn latest_is_the_newest_version_and_not_the_first_listed() {
    let releases: &[(&str, &str, &[&str])] =
        &[("2.9.2", "", &[LINUX]), ("2.35.2", "", &[LINUX]), ("2.10.3", "", &[LINUX])];
    assert_eq!(version(releases, "latest").as_deref(), Some("2.35.2"));
}

#[test]
fn skips_a_version_the_catalog_lists_without_store_paths() {
    let releases: &[(&str, &str, &[&str])] = &[
        ("3.0.0", "", &["x86_64-linux?", ARM_LINUX]),
        ("2.0.0", "", &[LINUX, ARM_LINUX]),
        ("1.0.0", "", &[LINUX]),
    ];
    assert_eq!(version(releases, "latest").as_deref(), Some("2.0.0"));
    assert_eq!(
        resolved(releases, "latest", &[ARM_LINUX]),
        Some(("3.0.0".to_string(), vec![format!("3.0.0 at {ARM_LINUX}")])),
    );
}

#[test]
fn picks_one_version_that_every_system_has() {
    let releases: &[(&str, &str, &[&str])] = &[
        ("3.0.0", "", &[LINUX]),
        ("2.0.0", "", &[ARM_LINUX, LINUX]),
        ("1.0.0", "", &[LINUX, ARM_LINUX]),
    ];
    assert_eq!(
        resolved(releases, "latest", &[LINUX, ARM_LINUX]),
        Some((
            "2.0.0".to_string(),
            vec![format!("2.0.0 at {ARM_LINUX}"), format!("2.0.0 at {LINUX}"),]
        )),
    );
}

#[test]
fn prefers_a_release_to_a_newer_prerelease() {
    let releases: &[(&str, &str, &[&str])] = &[
        ("2.36pre20260912_203f85b2", "", &[LINUX]),
        ("3.15.0rc2", "", &[LINUX]),
        ("2.35.2", "", &[LINUX]),
    ];
    assert_eq!(version(releases, "latest").as_deref(), Some("2.35.2"));
    assert_eq!(version(releases, "2").as_deref(), Some("2.35.2"));
}

#[test]
fn resolves_to_a_prerelease_when_nothing_else_matches() {
    let releases: &[(&str, &str, &[&str])] =
        &[("3.15.0rc2", "", &[LINUX]), ("3.15.0rc1", "", &[LINUX]), ("3.14.4", "", &[LINUX])];
    assert_eq!(version(releases, "3.15").as_deref(), Some("3.15.0rc2"));
    assert_eq!(version(releases, "3.15.0rc1").as_deref(), Some("3.15.0rc1"));
}

#[test]
fn a_prefix_ends_where_a_part_of_the_version_ends() {
    let releases: &[(&str, &str, &[&str])] = &[
        ("2.36.0", "", &[LINUX]),
        ("2.3.18", "", &[LINUX]),
        ("2.3.16", "", &[LINUX]),
        ("5.2p37", "", &[LINUX]),
    ];
    assert_eq!(version(releases, "2.3").as_deref(), Some("2.3.18"));
    assert_eq!(version(releases, "5.2").as_deref(), Some("5.2p37"));
    assert_eq!(version(releases, "2.1"), None);
}

#[test]
fn prefers_the_exact_version_to_one_that_continues_it() {
    let releases: &[(&str, &str, &[&str])] =
        &[("3.0.8-bin", "", &[LINUX]), ("3.0.8", "", &[LINUX]), ("3.0.8+1", "", &[LINUX])];
    assert_eq!(version(releases, "3.0.8").as_deref(), Some("3.0.8"));
    assert_eq!(version(releases, "3.0").as_deref(), Some("3.0.8+1"));
}

#[test]
fn prefers_the_entry_of_a_version_that_was_updated_last() {
    let releases: &[(&str, &str, &[&str])] = &[
        ("1.0.0", "2026-07-05T10:35:43Z", &["x86_64-linux?"]),
        ("1.0.0", "2026-06-01T00:00:00Z", &[LINUX]),
        ("1.0.0", "2026-07-01T00:00:00Z", &[LINUX]),
    ];
    assert_eq!(
        resolved(releases, "latest", &[LINUX]),
        Some(("1.0.0".to_string(), vec![format!("1.0.0 at {LINUX} 2026-07-01T00:00:00Z")])),
    );
}

#[test]
fn tells_a_missing_version_from_one_without_a_build() {
    let releases: &[(&str, &str, &[&str])] = &[("1.0.0", "", &["x86_64-linux?", ARM_LINUX])];
    let systems = [LINUX.to_string()];
    let document = document(releases);
    assert!(matches!(newest(&document.releases, "2", &systems), Err(Failure::NotFound)));
    assert!(matches!(newest(&document.releases, "1", &systems), Err(Failure::NoBuild)));
    assert!(matches!(newest(&[], "latest", &systems), Err(Failure::NotFound)));
}

#[test]
fn installs_the_default_outputs() {
    let document: PackageDocument = serde_json::from_str(&format!(
        r#"{{"releases":[{{"version":"1.0.0","platforms":[{{
            "system":"{LINUX}","attribute_path":"tool","commit_hash":"0123abc","outputs":[
                {{"name":"out","path":"/nix/store/{hash}-tool-1.0.0","default":true}},
                {{"name":"dev","path":"/nix/store/{hash}-tool-1.0.0-dev"}}]}}]}}]}}"#,
        hash = "0".repeat(32),
    ))
    .expect("parse the document");
    let package = newest(&document.releases, "latest", &[LINUX.to_string()]).ok().expect("resolve");
    let system = &package.systems[LINUX];
    assert_eq!(system.outputs.keys().collect::<Vec<_>>(), ["out"]);
    assert_eq!((system.nixpkgs.as_str(), system.attr.as_str()), ("0123abc", "tool"));
}

#[test]
fn reports_a_store_path_that_does_not_parse() {
    let document: PackageDocument = serde_json::from_str(&format!(
        r#"{{"releases":[{{"version":"1.0.0","platforms":[{{
            "system":"{LINUX}","attribute_path":"tool","commit_hash":"0123abc",
            "outputs":[{{"name":"out","path":"/usr/lib/tool","default":true}}]}}]}}]}}"#,
    ))
    .expect("parse the document");
    let found = newest(&document.releases, "latest", &[LINUX.to_string()]);
    assert!(matches!(found, Err(Failure::Invalid(_))));
}
