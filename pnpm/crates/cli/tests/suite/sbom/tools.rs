use super::run_sbom_json;
use serde_json::{
    Value,
    json,
};
use std::fs;
use tempfile::TempDir;

const LINUX_HASH: &str = "sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
const MACOS_HASH: &str = "sha256-BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBA=";

/// A lockfile entry of a tool whose release has a file for Linux and one for
/// macOS.
struct LockedTool {
    alias: &'static str,
    /// The version part of the lockfile key, such as `gh-release:acme/tools@1.0.0`.
    reference: &'static str,
    version: &'static str,
    linux_url: &'static str,
    macos_url: &'static str,
}

fn project_with_tools(tools: &[LockedTool]) -> TempDir {
    let project = TempDir::new().expect("create project");
    fs::write(
        project.path().join("package.json"),
        json!({ "name": "tools-app", "version": "1.0.0" }).to_string(),
    )
    .expect("write package.json");
    let importer: String = tools
        .iter()
        .map(importer_entry)
        .collect();
    let packages: String = tools
        .iter()
        .map(locked_package)
        .collect();
    let snapshots: String = tools
        .iter()
        .map(locked_snapshot)
        .collect();
    write_lockfile(&project, &importer, &packages, &snapshots);
    project
}

fn importer_entry(LockedTool { alias, reference, .. }: &LockedTool) -> String {
    format!("      {alias}:\n        specifier: {reference}\n        version: {reference}\n")
}

fn locked_snapshot(LockedTool { alias, reference, .. }: &LockedTool) -> String {
    format!("  {alias}@{reference}: {{}}\n")
}

fn locked_package(tool: &LockedTool) -> String {
    let LockedTool {
        alias,
        reference,
        version,
        linux_url,
        macos_url,
    } = tool;
    format!(
        "  {alias}@{reference}:
    resolution:
      type: variations
      variants:
        - resolution:
            type: binary
            archive: tarball
            bin: {alias}
            integrity: {LINUX_HASH}
            url: {linux_url}
          targets:
            - cpu: x64
              os: linux
            - cpu: x64
              libc: musl
              os: linux
        - resolution:
            type: binary
            archive: tarball
            bin: {alias}
            integrity: {MACOS_HASH}
            url: {macos_url}
          targets:
            - cpu: arm64
              os: darwin
    version: {version}
    hasBin: true
",
    )
}

fn write_lockfile(project: &TempDir, importer: &str, packages: &str, snapshots: &str) {
    fs::write(
        project.path().join("pnpm-lock.yaml"),
        format!(
            "lockfileVersion: '9.0'\nimporters:\n  .:\n    devDependencies:\n{importer}packages:\n{packages}snapshots:\n{snapshots}",
        ),
    )
    .expect("write pnpm-lock.yaml");
}

fn entry<'a>(entries: &'a Value, name: &str) -> &'a Value {
    entries
        .as_array()
        .expect("entries array")
        .iter()
        .find(|entry| entry["name"] == name)
        .unwrap_or_else(|| panic!("find {name} in {entries}"))
}

const OPENFEATURE: LockedTool = LockedTool {
    alias: "openfeature",
    reference: "gh-release:open-feature/cli@0.4.1",
    version: "0.4.1",
    linux_url: "https://github.com/open-feature/cli/releases/download/v0.4.1/openfeature_Linux_x86_64.tar.gz",
    macos_url: "https://github.com/open-feature/cli/releases/download/v0.4.1/openfeature_Darwin_arm64.tar.gz",
};

#[test]
fn cyclonedx_identifies_a_github_release_tool_by_its_repository() {
    let project = project_with_tools(&[OPENFEATURE]);
    let sbom = run_sbom_json(project.path(), "cyclonedx", &[]);

    dbg!(&sbom);
    let component = entry(&sbom["components"], "openfeature");
    assert_eq!(component["version"], "0.4.1");
    assert_eq!(component["purl"], "pkg:github/open-feature/cli@v0.4.1");
    assert_eq!(component["bom-ref"], "openfeature@gh-release:open-feature/cli@0.4.1");
    assert_eq!(
        component["externalReferences"],
        json!([
            {
                "type": "distribution",
                "url": OPENFEATURE.linux_url,
                "hashes": [{ "alg": "SHA-256", "content": "00".repeat(32) }],
                "comment": "linux-x64, linux-x64-musl",
            },
            {
                "type": "distribution",
                "url": OPENFEATURE.macos_url,
                "hashes": [{ "alg": "SHA-256", "content": format!("{}0410", "041041".repeat(10)) }],
                "comment": "darwin-arm64",
            },
        ]),
    );
    assert_eq!(
        sbom["dependencies"],
        json!([
            { "ref": "openfeature@gh-release:open-feature/cli@0.4.1", "dependsOn": [] },
            {
                "ref": "pkg:npm/tools-app@1.0.0",
                "dependsOn": ["openfeature@gh-release:open-feature/cli@0.4.1"],
            },
        ]),
    );
}

#[test]
fn spdx_lists_every_platform_download_of_a_github_release_tool() {
    let project = project_with_tools(&[OPENFEATURE]);
    let sbom = run_sbom_json(project.path(), "spdx", &[]);

    let package = entry(&sbom["packages"], "openfeature");
    dbg!(package);
    assert_eq!(
        package["externalRefs"][0]["referenceLocator"],
        "pkg:github/open-feature/cli@v0.4.1",
    );
    assert_eq!(package["downloadLocation"], "NOASSERTION");
    assert_eq!(package.get("checksums"), None);
    assert_eq!(
        package["sourceInfo"],
        format!(
            "linux-x64, linux-x64-musl: {}\ndarwin-arm64: {}",
            OPENFEATURE.linux_url, OPENFEATURE.macos_url,
        ),
    );
}

#[test]
fn tools_of_one_github_release_stay_separate_components() {
    let tool = |alias, reference| LockedTool {
        alias,
        reference,
        version: "1.0.0",
        linux_url: "https://github.com/acme/tools/releases/download/v1.0.0/linux.tar.gz",
        macos_url: "https://github.com/acme/tools/releases/download/v1.0.0/macos.tar.gz",
    };
    let project = project_with_tools(&[
        tool("tool-a", "gh-release:acme/tools@1.0.0"),
        tool("tool-b", "gh-release:acme/tools@1.0.0"),
    ]);

    let cyclonedx = run_sbom_json(project.path(), "cyclonedx", &[]);
    for name in ["tool-a", "tool-b"] {
        let component = entry(&cyclonedx["components"], name);
        assert_eq!(component["purl"], "pkg:github/acme/tools@v1.0.0");
        assert_eq!(component["bom-ref"], format!("{name}@gh-release:acme/tools@1.0.0"));
    }

    let spdx = run_sbom_json(project.path(), "spdx", &[]);
    let depended_on = spdx["relationships"]
        .as_array()
        .expect("relationships array")
        .iter()
        .filter(|relationship| relationship["relationshipType"] == "DEPENDS_ON")
        .count();
    assert_eq!(depended_on, 2);
}

#[test]
fn a_tool_downloaded_from_elsewhere_has_a_generic_purl() {
    let project = project_with_tools(&[
        LockedTool {
            alias: "k8s",
            reference: "aqua:kubernetes/kubernetes/kubectl@1.35.0",
            version: "1.35.0",
            linux_url: "https://user:secret@dl.example.com/linux/kubectl?token=secret#secret",
            macos_url: "https://dl.example.com/darwin/kubectl",
        },
        LockedTool {
            alias: "node",
            reference: "runtime:24.6.0",
            version: "24.6.0",
            linux_url: "https://nodejs.org/download/release/v24.6.0/node-v24.6.0-linux-x64.tar.gz",
            macos_url: "https://nodejs.org/download/release/v24.6.0/node-v24.6.0-darwin-arm64.tar.gz",
        },
        LockedTool {
            alias: "split",
            reference: "aqua:acme/split@1.0.0",
            version: "1.0.0",
            linux_url: "https://github.com/acme/split/releases/download/v1.0.0/linux.tar.gz",
            macos_url: "https://github.com/acme/split-macos/releases/download/v1.0.0/macos.tar.gz",
        },
    ]);
    let sbom = run_sbom_json(project.path(), "cyclonedx", &[]);

    let purl = |name| &entry(&sbom["components"], name)["purl"];
    assert_eq!(purl("k8s"), "pkg:generic/kubernetes/kubernetes/kubectl@1.35.0");
    assert_eq!(purl("node"), "pkg:generic/node@24.6.0");
    assert_eq!(purl("split"), "pkg:generic/acme/split@1.0.0");
    assert_eq!(
        entry(&sbom["components"], "k8s")["externalReferences"][0]["url"],
        "https://dl.example.com/linux/kubectl",
    );

    let spdx = run_sbom_json(project.path(), "spdx", &[]);
    let source_info = entry(&spdx["packages"], "k8s")["sourceInfo"].as_str().expect("sourceInfo");
    eprintln!("SOURCE INFO:\n{source_info}\n");
    assert!(!source_info.contains("secret"));
}

fn project_with_jq_for_linux(url: &str) -> TempDir {
    let project = TempDir::new().expect("create project");
    write_lockfile(
        &project,
        "      jq:\n        specifier: aqua:jqlang/jq@1.8.2\n        version: aqua:jqlang/jq@1.8.2\n",
        &format!(
            "  jq@aqua:jqlang/jq@1.8.2:
    resolution:
      type: variations
      variants:
        - resolution:
            type: binary
            archive: file
            bin: jq
            integrity: {LINUX_HASH}
            url: {url}
          targets:
            - cpu: x64
              os: linux
    version: 1.8.2
",
        ),
        "  jq@aqua:jqlang/jq@1.8.2: {}\n",
    );
    project
}

#[test]
fn a_tool_locked_for_one_platform_has_one_download() {
    let url = "https://github.com/jqlang/jq/releases/download/jq-1.8.2/jq-linux-amd64";
    let project = project_with_jq_for_linux(url);
    let sbom = run_sbom_json(project.path(), "spdx", &[]);

    let package = entry(&sbom["packages"], "jq");
    assert_eq!(package["downloadLocation"], url);
    assert_eq!(package["checksums"][0]["checksumValue"], "00".repeat(32));
    assert_eq!(package.get("sourceInfo"), None);
    assert_eq!(package["externalRefs"][0]["referenceLocator"], "pkg:github/jqlang/jq@jq-1.8.2");
}

#[test]
fn the_only_download_of_a_tool_is_listed_without_credentials() {
    let project =
        project_with_jq_for_linux("https://user:secret@dl.example.com/jq?token=secret#secret");

    let spdx = run_sbom_json(project.path(), "spdx", &[]);
    assert_eq!(entry(&spdx["packages"], "jq")["downloadLocation"], "https://dl.example.com/jq");
    let cyclonedx = run_sbom_json(project.path(), "cyclonedx", &[]);
    assert_eq!(
        entry(&cyclonedx["components"], "jq")["externalReferences"][0]["url"],
        "https://dl.example.com/jq",
    );
}

#[test]
fn credentials_in_a_github_download_do_not_change_the_purl() {
    let project = project_with_jq_for_linux(
        "https://user:secret@github.com/jqlang/jq/releases/download/jq-1.8.2/jq-linux-amd64?token=secret",
    );
    let sbom = run_sbom_json(project.path(), "cyclonedx", &[]);

    assert_eq!(entry(&sbom["components"], "jq")["purl"], "pkg:github/jqlang/jq@jq-1.8.2");
}

#[test]
fn a_crate_tool_has_a_cargo_purl() {
    let project = TempDir::new().expect("create project");
    write_lockfile(
        &project,
        "      cargo-nextest:\n        specifier: crate:cargo-nextest@0.9.100\n        version: crate:0.9.100\n",
        &format!(
            "  cargo-nextest@crate:0.9.100:\n    resolution: {{type: crate, integrity: {LINUX_HASH}}}\n    version: 0.9.100\n",
        ),
        "  cargo-nextest@crate:0.9.100: {}\n",
    );
    let sbom = run_sbom_json(project.path(), "cyclonedx", &[]);

    assert_eq!(
        entry(&sbom["components"], "cargo-nextest")["purl"],
        "pkg:cargo/cargo-nextest@0.9.100",
    );
}
