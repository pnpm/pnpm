//! Installing a tool of the tool registry from a lockfile, and the rules
//! about where a manifest may list one.

use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_graph_hasher::{
    host_arch,
    host_platform,
};
use serde_json::json;
use std::{
    fs,
    path::Path,
    process::Command,
};

use crate::install_runtimes::prepare_workspace;

const SCRIPT: &str = "#!/bin/sh\necho tool-ran\n";

fn command(workspace: &Path) -> Command {
    Command::cargo_bin("pnpm").unwrap().with_current_dir(workspace)
}

/// A lockfile that pins `aqua:acme/tool@^1.2.0` to a program served at
/// `url`, for the host only.
fn write_tool_lockfile(workspace: &Path, url: &str, integrity: &str) {
    let command_path = if host_platform() == "win32" { "tool.exe" } else { "tool" };
    let lockfile = json!({
        "lockfileVersion": "9.0",
        "settings": {
            "addMissingPeerTypes": true,
            "autoDedupe": true,
            "autoInstallPeers": true,
            "dedupeInjectedDeps": true,
            "excludeLinksFromLockfile": false,
            "linkWorkspacePackages": false,
        },
        "importers": {
            ".": {
                "devDependencies": {
                    "tool": {
                        "specifier": "aqua:acme/tool@^1.2.0",
                        "version": "aqua:acme/tool@1.2.3",
                    },
                },
            },
        },
        "packages": {
            "tool@aqua:acme/tool@1.2.3": {
                "hasBin": true,
                "version": "1.2.3",
                "resolution": {
                    "type": "variations",
                    "variants": [{
                        "targets": [{ "os": host_platform(), "cpu": host_arch() }],
                        "resolution": {
                            "type": "binary",
                            "archive": "file",
                            "url": url,
                            "integrity": integrity,
                            "bin": { "tool": command_path },
                        },
                    }],
                },
            },
        },
        "snapshots": { "tool@aqua:acme/tool@1.2.3": {} },
    });
    fs::write(workspace.join("pnpm-lock.yaml"), serde_saphyr::to_string(&lockfile).unwrap())
        .unwrap();
}

/// A project that depends on `gh-release:acme/kit@^2` as `kit-cli`, with a
/// lockfile that pins it to `resolution`, for the host only.
fn write_release_tool_project(workspace: &Path, resolution: &serde_json::Value) {
    let manifest = json!({ "devDependencies": { "kit-cli": "gh-release:acme/kit@^2" } });
    fs::write(workspace.join("package.json"), manifest.to_string()).unwrap();
    let lockfile = json!({
        "lockfileVersion": "9.0",
        "settings": {
            "addMissingPeerTypes": true,
            "autoDedupe": true,
            "autoInstallPeers": true,
            "dedupeInjectedDeps": true,
            "excludeLinksFromLockfile": false,
            "linkWorkspacePackages": false,
        },
        "importers": {
            ".": {
                "devDependencies": {
                    "kit-cli": {
                        "specifier": "gh-release:acme/kit@^2",
                        "version": "gh-release:acme/kit@2.0.0",
                    },
                },
            },
        },
        "packages": {
            "kit-cli@gh-release:acme/kit@2.0.0": {
                "hasBin": true,
                "version": "2.0.0",
                "resolution": {
                    "type": "variations",
                    "variants": [{
                        "targets": [{ "os": host_platform(), "cpu": host_arch() }],
                        "resolution": resolution,
                    }],
                },
            },
        },
        "snapshots": { "kit-cli@gh-release:acme/kit@2.0.0": {} },
    });
    fs::write(workspace.join("pnpm-lock.yaml"), serde_saphyr::to_string(&lockfile).unwrap())
        .unwrap();
}

fn integrity_of(bytes: &[u8]) -> String {
    ssri::IntegrityOpts::new()
        .algorithm(ssri::Algorithm::Sha256)
        .chain(bytes)
        .result()
        .to_string()
}

#[test]
fn a_tool_that_is_one_program_installs_from_the_lockfile_and_runs() {
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "");
    let mut server = mockito::Server::new();
    let download = server
        .mock("GET", "/tool-download")
        .with_body(SCRIPT)
        .expect(1)
        .create();
    let manifest = json!({ "devDependencies": { "tool": "aqua:acme/tool@^1.2.0" } });
    fs::write(workspace.join("package.json"), manifest.to_string()).unwrap();
    let url = format!("{}/tool-download", server.url());
    write_tool_lockfile(&workspace, &url, &integrity_of(SCRIPT.as_bytes()));

    command(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();

    download.assert();
    let program = workspace
        .join("node_modules/.pnpm-tools/tool")
        .join(if host_platform() == "win32" { "tool.exe" } else { "tool" });
    assert_eq!(fs::read_to_string(&program).unwrap(), SCRIPT);
    let manifest: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(workspace.join("node_modules/.pnpm-tools/tool/package.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["name"], "tool");
    assert_eq!(manifest["version"], "1.2.3");
    #[cfg(unix)]
    {
        let output = Command::new(workspace.join("node_modules/.bin/tool")).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout), "tool-ran\n");
    }

    // A second install needs neither the lockfile's URL nor the network.
    fs::remove_dir_all(workspace.join("node_modules")).unwrap();
    command(&workspace)
        .with_args(["install", "--frozen-lockfile", "--offline"])
        .assert()
        .success();
    assert!(program.exists());
}

/// A `gh-release:` archive is stored without its top-level directory, at
/// the path its resolution recorded for the command.
#[cfg(unix)]
#[test]
fn a_github_release_archive_installs_from_the_lockfile_and_runs() {
    use std::io::Write;
    let mut tar = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(SCRIPT.len() as u64);
    header.set_mode(0o755);
    // Written raw: `set_path` would drop the leading `./`, which extraction
    // removes in place of the top-level directory.
    let path = b"./kit-x86_64-unknown-linux-musl/kit-cli";
    header.as_old_mut().name[..path.len()].copy_from_slice(path);
    header.set_cksum();
    tar.append(&header, SCRIPT.as_bytes()).unwrap();
    let mut archive = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    archive
        .write_all(&tar.into_inner().unwrap())
        .unwrap();
    let archive = archive.finish().unwrap();
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "");
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/kit.tar.gz")
        .with_body(&archive)
        .expect(1)
        .create();
    write_release_tool_project(
        &workspace,
        &json!({
            "type": "binary",
            "archive": "tarball",
            "url": format!("{}/kit.tar.gz", server.url()),
            "integrity": integrity_of(&archive),
            "bin": { "kit-cli": "kit-x86_64-unknown-linux-musl/kit-cli" },
        }),
    );

    command(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();

    let output = Command::new(workspace.join("node_modules/.bin/kit-cli")).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout), "tool-ran\n");
}

/// A flat archive's `docs/package.json` lands at the package root once
/// extraction drops its first path segment. The manifest pnpm writes for the
/// tool still decides the commands: <https://github.com/pnpm/pnpm/issues/18810>.
#[cfg(unix)]
#[test]
fn a_package_json_in_a_release_archive_does_not_replace_the_tool_manifest() {
    use std::io::Write;
    let mut tar = tar::Builder::new(Vec::new());
    let mut append = |path: &str, mode: u32, contents: &[u8]| {
        let mut header = tar::Header::new_gnu();
        header.set_size(contents.len() as u64);
        header.set_mode(mode);
        tar.append_data(&mut header, path, contents).unwrap();
    };
    append("kit-cli", 0o755, SCRIPT.as_bytes());
    append("docs/package.json", 0o644, br#"{"bin":{"docs-cli":"kit-cli"}}"#);
    let mut archive = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    archive
        .write_all(&tar.into_inner().unwrap())
        .unwrap();
    let archive = archive.finish().unwrap();
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "");
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/kit.tar.gz")
        .with_body(&archive)
        .expect(1)
        .create();
    write_release_tool_project(
        &workspace,
        &json!({
            "type": "binary",
            "archive": "tarball",
            "url": format!("{}/kit.tar.gz", server.url()),
            "integrity": integrity_of(&archive),
            "bin": { "kit-cli": "kit-cli" },
        }),
    );

    command(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();

    let output = Command::new(workspace.join("node_modules/.bin/kit-cli")).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout), "tool-ran\n");
    assert!(!workspace.join("node_modules/.bin/docs-cli").exists());
    let manifest: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(workspace.join("node_modules/.pnpm-tools/kit-cli/package.json"))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["bin"], json!({ "kit-cli": "kit-cli" }));
}

#[cfg(unix)]
#[test]
fn a_command_that_the_archive_links_to_its_program_runs() {
    use std::io::Write;
    let mut tar = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(SCRIPT.len() as u64);
    header.set_mode(0o755);
    header.set_cksum();
    tar.append_data(&mut header, "kit-2.0.0/bin/kit-2", SCRIPT.as_bytes()).unwrap();
    let mut link = tar::Header::new_gnu();
    link.set_entry_type(tar::EntryType::Symlink);
    link.set_size(0);
    tar.append_link(&mut link, "kit-2.0.0/bin/kit-cli", "kit-2").unwrap();
    let mut archive = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    archive
        .write_all(&tar.into_inner().unwrap())
        .unwrap();
    let archive = archive.finish().unwrap();
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "");
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/kit.tar.gz")
        .with_body(&archive)
        .expect(1)
        .create();
    write_release_tool_project(
        &workspace,
        &json!({
            "type": "binary",
            "archive": "tarball",
            "url": format!("{}/kit.tar.gz", server.url()),
            "integrity": integrity_of(&archive),
            "bin": { "kit-cli": "bin/kit-cli" },
        }),
    );

    command(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();

    let output = Command::new(workspace.join("node_modules/.bin/kit-cli")).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout), "tool-ran\n");
}

/// A `.tar.zst` archive compressed as `zstd --long=27` writes it, whose
/// command is a link to its program.
#[test]
#[cfg_attr(not(unix), ignore = "the program is a POSIX shell script")]
fn a_zstd_release_archive_installs_from_the_lockfile_and_runs() {
    use std::io::Write;
    let mut tar = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(SCRIPT.len() as u64);
    header.set_mode(0o755);
    header.set_cksum();
    tar.append_data(&mut header, "kit-2.0.0/bin/kit-2", SCRIPT.as_bytes()).unwrap();
    let mut link = tar::Header::new_gnu();
    link.set_entry_type(tar::EntryType::Symlink);
    link.set_size(0);
    tar.append_link(&mut link, "kit-2.0.0/bin/kit-cli", "kit-2").unwrap();
    let mut encoder = zstd::stream::write::Encoder::new(Vec::new(), 19).unwrap();
    encoder.long_distance_matching(true).unwrap();
    encoder.window_log(27).unwrap();
    encoder
        .write_all(&tar.into_inner().unwrap())
        .unwrap();
    let archive = encoder.finish().unwrap();
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "");
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/kit.tar.zst")
        .with_body(&archive)
        .expect(1)
        .create();
    write_release_tool_project(
        &workspace,
        &json!({
            "type": "binary",
            "archive": "tar.zst",
            "url": format!("{}/kit.tar.zst", server.url()),
            "integrity": integrity_of(&archive),
            "bin": { "kit-cli": "bin/kit-cli" },
        }),
    );

    command(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();

    let output = Command::new(workspace.join("node_modules/.bin/kit-cli")).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout), "tool-ran\n");
}

/// A `.tar.gz` archive of programs under `kit/`, each printing its name.
#[cfg(unix)]
fn programs_archive(names: &[&str]) -> Vec<u8> {
    use std::io::Write;
    let mut tar = tar::Builder::new(Vec::new());
    for name in names {
        let body = format!("#!/bin/sh\necho {name}\n");
        let mut header = tar::Header::new_gnu();
        header.set_size(body.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        tar.append_data(&mut header, format!("kit/{name}"), body.as_bytes())
            .unwrap();
    }
    let mut archive = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    archive
        .write_all(&tar.into_inner().unwrap())
        .unwrap();
    archive.finish().unwrap()
}

/// A corrected `format` locks the download the store already holds as a
/// program, now as an archive to unpack. The command's path stays the same:
/// the archive's program is named as the bare download was stored.
#[cfg(unix)]
#[test]
fn an_install_unpacks_a_download_first_locked_as_a_program() {
    let archive = programs_archive(&["kit-cli"]);
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "");
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/kit")
        .with_body(&archive)
        .create();
    for kind in ["file", "tarball"] {
        let resolution = json!({
            "type": "binary",
            "archive": kind,
            "url": format!("{}/kit", server.url()),
            "integrity": integrity_of(&archive),
            "bin": { "kit-cli": "kit-cli" },
        });
        write_release_tool_project(&workspace, &resolution);
        command(&workspace)
            .with_args(["install", "--frozen-lockfile"])
            .assert()
            .success();
    }
    let output = Command::new(workspace.join("node_modules/.bin/kit-cli")).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout), "kit-cli\n");
}

/// The slot of the global virtual store is found by the package and its
/// download, which a corrected command or format leaves as they were.
#[cfg(unix)]
#[test]
fn the_global_virtual_store_replaces_a_tool_whose_command_or_format_changed() {
    let archive = programs_archive(&["kit-cli", "other"]);
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    let settings = "storeDir: ../store\ncacheDir: ../cache\nvirtualStoreType: global\n";
    fs::write(workspace.join("pnpm-workspace.yaml"), settings).unwrap();
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/kit")
        .with_body(&archive)
        .create();
    let locked_as = |kind: &str, command: &str| {
        json!({
            "type": "binary",
            "archive": kind,
            "url": format!("{}/kit", server.url()),
            "integrity": integrity_of(&archive),
            "bin": { "kit-cli": command },
        })
    };
    let locked = [
        (locked_as("file", "kit-cli"), None),
        (locked_as("tarball", "kit-cli"), Some("kit-cli\n")),
        (locked_as("tarball", "other"), Some("other\n")),
    ];
    for (resolution, expected) in locked {
        write_release_tool_project(&workspace, &resolution);
        command(&workspace)
            .with_args(["install", "--frozen-lockfile"])
            .assert()
            .success();
        if let Some(expected) = expected {
            let output =
                Command::new(workspace.join("node_modules/.bin/kit-cli")).output().unwrap();
            assert_eq!(String::from_utf8_lossy(&output.stdout), expected);
        }
    }
}

/// A changed `ghReleaseTools` entry locks another download, or another
/// program of the same archive, under the key the tool already has.
#[cfg(unix)]
#[test]
fn an_install_replaces_a_tool_whose_locked_download_or_command_changed() {
    let program = |output: &str| format!("#!/bin/sh\necho {output}\n");
    let archive = programs_archive(&["first", "second"]);
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "");
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/kit.tar.gz")
        .with_body(&archive)
        .create();
    server
        .mock("GET", "/kit")
        .with_body(program("alone"))
        .create();
    let from_archive = |command: &str| {
        json!({
            "type": "binary",
            "archive": "tarball",
            "url": format!("{}/kit.tar.gz", server.url()),
            "integrity": integrity_of(&archive),
            "bin": { "kit-cli": command },
        })
    };
    let alone = json!({
        "type": "binary",
        "archive": "file",
        "url": format!("{}/kit", server.url()),
        "integrity": integrity_of(program("alone").as_bytes()),
        "bin": { "kit-cli": "kit-cli" },
    });

    let locked = [
        (from_archive("first"), "first\n"),
        (from_archive("second"), "second\n"),
        (alone, "alone\n"),
    ];
    for (resolution, expected) in locked {
        write_release_tool_project(&workspace, &resolution);
        command(&workspace)
            .with_args(["install", "--frozen-lockfile"])
            .assert()
            .success();
        let output = Command::new(workspace.join("node_modules/.bin/kit-cli")).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout), expected);
    }
}

/// The lockfile was written without the entry `ghReleaseTools` now has for
/// the tool's repository.
#[test]
fn frozen_install_reports_a_changed_release_tool_entry() {
    let root = tempfile::tempdir().unwrap();
    let workspace =
        prepare_workspace(&root, "ghReleaseTools:\n  acme/kit:\n    asset: kit-{{.OS}}\n");
    write_release_tool_project(
        &workspace,
        &json!({
            "type": "binary",
            "archive": "file",
            "url": "https://example.invalid/kit",
            "integrity": integrity_of(SCRIPT.as_bytes()),
            "bin": { "kit-cli": "kit-cli" },
        }),
    );
    let output = command(&workspace)
        .with_args(["install", "--offline", "--frozen-lockfile"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("ERR_PNPM_LOCKFILE_CONFIG_MISMATCH"), "{stderr}");
    assert!(stderr.contains("ghReleaseTools"), "{stderr}");
}

#[test]
fn fetch_caches_the_selected_tool_variants_and_install_links_only_the_host_tool() {
    let foreign_os = if host_platform() == "darwin" { "linux" } else { "darwin" };
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(
        &root,
        &format!("supportedArchitectures:\n  fetch: [current, {foreign_os}-x64]\n"),
    );
    let mut server = mockito::Server::new();
    let local = server
        .mock("GET", "/local")
        .with_body(SCRIPT)
        .expect(1)
        .create();
    let foreign = server
        .mock("GET", "/foreign")
        .with_body("foreign binary")
        .expect(1)
        .create();
    fs::write(
        workspace.join("package.json"),
        json!({"devDependencies":{"tool":"aqua:acme/tool@^1.2.0"}}).to_string(),
    )
    .unwrap();
    write_tool_lockfile(
        &workspace,
        &format!("{}/local", server.url()),
        &integrity_of(SCRIPT.as_bytes()),
    );
    let path = workspace.join("pnpm-lock.yaml");
    let mut lockfile = crate::_utils::parse_lockfile_value(&fs::read_to_string(&path).unwrap());
    let variants = lockfile["packages"]["tool@aqua:acme/tool@1.2.3"]["resolution"]["variants"]
        .as_array_mut()
        .unwrap();
    variants.push(json!({"targets":[{"os":foreign_os,"cpu":"x64"}],"resolution":{"type":"binary","archive":"file","url":format!("{}/foreign",server.url()),"integrity":integrity_of(b"foreign binary"),"bin":{"tool":"tool"}}}));
    fs::write(&path, serde_saphyr::to_string(&lockfile).unwrap()).unwrap();
    command(&workspace)
        .with_args(["install", "--prod", "--frozen-lockfile", "--offline"])
        .assert()
        .success();
    let settings = workspace.join("pnpm-workspace.yaml");
    let all_targets = fs::read_to_string(&settings).unwrap();
    fs::write(&settings, all_targets.replace("current, ", "")).unwrap();
    let both_variants = fs::read(&path).unwrap();
    lockfile["packages"]["tool@aqua:acme/tool@1.2.3"]["resolution"]["variants"]
        .as_array_mut()
        .unwrap()
        .remove(0);
    fs::write(&path, serde_saphyr::to_string(&lockfile).unwrap()).unwrap();
    command(&workspace)
        .with_arg("fetch")
        .assert()
        .success();
    foreign.assert();
    fs::write(settings, all_targets).unwrap();
    fs::write(&path, both_variants).unwrap();
    command(&workspace)
        .with_arg("fetch")
        .assert()
        .success();
    local.assert();
    foreign.assert();
    command(&workspace)
        .with_args(["install", "--offline", "--frozen-lockfile"])
        .assert()
        .success();
    let name = if host_platform() == "win32" { "tool.exe" } else { "tool" };
    assert_eq!(
        fs::read_to_string(workspace.join("node_modules/.pnpm-tools/tool").join(name)).unwrap(),
        SCRIPT,
    );
}

#[test]
fn frozen_install_reports_a_missing_required_tool_platform() {
    let root = tempfile::tempdir().unwrap();
    let workspace =
        prepare_workspace(&root, "supportedArchitectures: { required: [freebsd-arm64] }\n");
    fs::write(
        workspace.join("package.json"),
        json!({"devDependencies":{"tool":"aqua:acme/tool@^1.2.0"}}).to_string(),
    )
    .unwrap();
    write_tool_lockfile(
        &workspace,
        "https://example.invalid/tool",
        &integrity_of(SCRIPT.as_bytes()),
    );
    let output = command(&workspace)
        .with_args(["install", "--offline", "--frozen-lockfile"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("tool") && stderr.contains("freebsd-arm64"), "{stderr}");
}

/// `--no-runtime` leaves out the Node.js, Bun, or Deno a project pins.
/// A tool of the registry is not one of those.
#[test]
fn no_runtime_still_installs_a_tool() {
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "");
    let mut server = mockito::Server::new();
    let download = server
        .mock("GET", "/tool-download")
        .with_body(SCRIPT)
        .expect(1)
        .create();
    let manifest = json!({ "devDependencies": { "tool": "aqua:acme/tool@^1.2.0" } });
    fs::write(workspace.join("package.json"), manifest.to_string()).unwrap();
    let url = format!("{}/tool-download", server.url());
    write_tool_lockfile(&workspace, &url, &integrity_of(SCRIPT.as_bytes()));

    command(&workspace)
        .with_args(["install", "--frozen-lockfile", "--no-runtime"])
        .assert()
        .success();

    download.assert();
    assert!(workspace.join("node_modules/.bin/tool").exists());
}

#[test]
fn a_download_that_does_not_match_its_hash_is_not_installed() {
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "fetchRetryMintimeout: 1\nfetchRetryMaxtimeout: 1\n");
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/tool-download")
        .with_body("something else")
        .create();
    let manifest = json!({ "devDependencies": { "tool": "aqua:acme/tool@^1.2.0" } });
    fs::write(workspace.join("package.json"), manifest.to_string()).unwrap();
    let url = format!("{}/tool-download", server.url());
    write_tool_lockfile(&workspace, &url, &integrity_of(SCRIPT.as_bytes()));

    let output = command(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .output()
        .unwrap();

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Integrity check failed"), "stderr was:\n{stderr}");
    assert!(!workspace.join("node_modules/.pnpm-tools/tool").exists());
}

#[test]
fn a_tool_outside_dev_dependencies_fails_the_install() {
    for field in ["dependencies", "optionalDependencies"] {
        let root = tempfile::tempdir().unwrap();
        let workspace = prepare_workspace(&root, "");
        let manifest = json!({ "name": "app", field: { "tool": "aqua:acme/tool@^1.2.0" } });
        fs::write(workspace.join("package.json"), manifest.to_string()).unwrap();

        let output = command(&workspace)
            .with_args(["install"])
            .output()
            .unwrap();

        assert!(!output.status.success(), "{field}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        let expected = format!(
            "The {field} field named 'tool' of package 'app' asks for an aqua:, gh-release:, or crate: tool",
        );
        assert!(stderr.contains(&expected), "stderr was:\n{stderr}");
        assert!(stderr.contains("devDependencies"), "stderr was:\n{stderr}");
    }
}

/// The group is checked before the tool is looked up, so the catalog entry
/// that catalog mode writes is never saved for a tool `add` rejects.
#[test]
fn adding_a_tool_outside_dev_dependencies_writes_nothing() {
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "catalogMode: strict\n");
    let manifest = json!({ "name": "app" }).to_string();
    fs::write(workspace.join("package.json"), &manifest).unwrap();
    let workspace_yaml = fs::read_to_string(workspace.join("pnpm-workspace.yaml")).unwrap();

    let output = command(&workspace)
        .with_args(["add", "aqua:acme/tool", "--save-prod"])
        .output()
        .unwrap();

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    let expected =
        "tool is an aqua:, gh-release:, or crate: tool, which can only be a development dependency";
    assert!(stderr.contains(expected), "stderr was:\n{stderr}");
    assert_eq!(fs::read_to_string(workspace.join("package.json")).unwrap(), manifest);
    let unchanged = fs::read_to_string(workspace.join("pnpm-workspace.yaml")).unwrap();
    assert_eq!(unchanged, workspace_yaml);
}

#[test]
fn a_catalog_does_not_take_a_tool_out_of_dev_dependencies() {
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "catalog:\n  tool: aqua:acme/tool@^1.2.0\n");
    let manifest = json!({ "name": "app", "dependencies": { "tool": "catalog:" } });
    fs::write(workspace.join("package.json"), manifest.to_string()).unwrap();

    let output = command(&workspace)
        .with_args(["install"])
        .output()
        .unwrap();

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    let expected = "The dependencies field named 'tool' of package 'app' asks for an aqua:, gh-release:, or crate: tool";
    assert!(stderr.contains(expected), "stderr was:\n{stderr}");
}

/// A peer counts: `autoInstallPeers` would install it for the project.
#[test]
fn a_tool_in_the_manifest_of_a_dependency_fails_the_install() {
    for field in ["dependencies", "peerDependencies"] {
        let root = tempfile::tempdir().unwrap();
        let workspace = prepare_workspace(&root, "");
        let dependency = workspace.join("vendored");
        fs::create_dir(&dependency).unwrap();
        let dependency_manifest = json!({
            "name": "vendored",
            "version": "1.0.0",
            field: { "tool": "aqua:acme/tool@^1.2.0" },
        });
        fs::write(dependency.join("package.json"), dependency_manifest.to_string()).unwrap();
        let manifest = json!({ "name": "app", "dependencies": { "vendored": "file:./vendored" } });
        fs::write(workspace.join("package.json"), manifest.to_string()).unwrap();

        let output = command(&workspace)
            .with_args(["install"])
            .output()
            .unwrap();

        assert!(!output.status.success(), "{field}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(
                "depends on an aqua:, gh-release:, or crate: tool: 'tool@aqua:acme/tool@^1.2.0'"
            ),
            "{field}: stderr was:\n{stderr}",
        );
    }
}

/// A project whose dev tool `tool` has an archive only for a platform the
/// host is not, locked as a resolve writes it. `meta` is the manifest's
/// `dependenciesMeta`.
fn write_foreign_tool_project(workspace: &Path, meta: Option<&serde_json::Value>) {
    let foreign_os = if host_platform() == "aix" { "sunos" } else { "aix" };
    write_tool_project_for(workspace, meta, (foreign_os, "ppc64"), "https://example.invalid/tool");
}

/// [`write_foreign_tool_project`] with the archive for `(os, cpu)` served at
/// `url`.
fn write_tool_project_for(
    workspace: &Path,
    meta: Option<&serde_json::Value>,
    (os, cpu): (&str, &str),
    url: &str,
) {
    let mut manifest = json!({ "devDependencies": { "tool": "aqua:acme/tool@^1.2.0" } });
    let mut importer = json!({
        "devDependencies": {
            "tool": { "specifier": "aqua:acme/tool@^1.2.0", "version": "aqua:acme/tool@1.2.3" },
        },
    });
    if let Some(meta) = meta {
        manifest["dependenciesMeta"] = meta.clone();
        importer["dependenciesMeta"] = meta.clone();
    }
    fs::write(workspace.join("package.json"), manifest.to_string()).unwrap();
    let lockfile = json!({
        "lockfileVersion": "9.0",
        "settings": {
            "addMissingPeerTypes": true,
            "autoDedupe": true,
            "autoInstallPeers": true,
            "dedupeInjectedDeps": true,
            "excludeLinksFromLockfile": false,
            "linkWorkspacePackages": false,
        },
        "importers": { ".": importer },
        "packages": {
            "tool@aqua:acme/tool@1.2.3": {
                "hasBin": true,
                "version": "1.2.3",
                "resolution": {
                    "type": "variations",
                    "variants": [{
                        "targets": [{ "os": os, "cpu": cpu }],
                        "resolution": {
                            "type": "binary",
                            "archive": "file",
                            "url": url,
                            "integrity": integrity_of(SCRIPT.as_bytes()),
                            "bin": { "tool": "tool" },
                        },
                    }],
                },
            },
        },
        "snapshots": { "tool@aqua:acme/tool@1.2.3": {} },
    });
    fs::write(workspace.join("pnpm-lock.yaml"), serde_saphyr::to_string(&lockfile).unwrap())
        .unwrap();
}

#[test]
fn a_dev_tool_that_dependencies_meta_marks_optional_is_skipped_on_an_unsupported_platform() {
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "");
    write_foreign_tool_project(&workspace, Some(&json!({ "tool": { "optional": true } })));

    command(&workspace)
        .with_args(["install", "--frozen-lockfile", "--offline"])
        .assert()
        .success();

    assert!(!workspace.join("node_modules/.pnpm-tools/tool").exists());
    assert!(!workspace.join("node_modules/.bin/tool").exists());
}

#[test]
fn a_dev_tool_with_no_archive_for_the_host_fails_the_install() {
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "");
    write_foreign_tool_project(&workspace, None);

    let output = command(&workspace)
        .with_args(["install", "--frozen-lockfile", "--offline"])
        .output()
        .unwrap();

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("NO_MATCHING_PLATFORM_VARIANT"), "{stderr}");
}

#[test]
fn fetch_caches_the_listed_platform_archive_of_an_optional_tool_the_host_cannot_install() {
    let foreign_os = if host_platform() == "darwin" { "linux" } else { "darwin" };
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(
        &root,
        &format!("supportedArchitectures:\n  fetch: [current, {foreign_os}-x64]\n"),
    );
    let mut server = mockito::Server::new();
    let foreign = server
        .mock("GET", "/foreign")
        .with_body(SCRIPT)
        .expect(1)
        .create();
    write_tool_project_for(
        &workspace,
        Some(&json!({ "tool": { "optional": true } })),
        (foreign_os, "x64"),
        &format!("{}/foreign", server.url()),
    );

    command(&workspace)
        .with_arg("fetch")
        .assert()
        .success();
    foreign.assert();

    command(&workspace)
        .with_args(["install", "--frozen-lockfile", "--offline"])
        .assert()
        .success();
    assert!(!workspace.join("node_modules/.pnpm-tools/tool").exists());
}

#[test]
fn a_listed_platform_archive_that_fails_to_download_leaves_a_skipped_optional_tool_out() {
    let foreign_os = if host_platform() == "darwin" { "linux" } else { "darwin" };
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(
        &root,
        &format!(
            "fetchRetries: 0\nsupportedArchitectures:\n  fetch: [current, {foreign_os}-x64]\n",
        ),
    );
    let mut server = mockito::Server::new();
    let foreign = server
        .mock("GET", "/foreign")
        .with_status(500)
        .create();
    write_tool_project_for(
        &workspace,
        Some(&json!({ "tool": { "optional": true } })),
        (foreign_os, "x64"),
        &format!("{}/foreign", server.url()),
    );

    command(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    foreign.assert();
    assert!(!workspace.join("node_modules/.pnpm-tools/tool").exists());
}

/// A frozen install of an archive-backed SDK tool such as `aqua:golang/go`
/// links every declared command and preserves sibling SDK directories so the
/// binary can locate its `GOROOT` relative to its own executable path.
#[test]
#[cfg_attr(not(unix), ignore = "the mock go and gofmt commands are POSIX shell scripts")]
fn a_frozen_go_tool_install_provides_both_commands_and_preserves_the_sdk_tree() {
    use std::io::Write;
    let go_script = concat!(
        "#!/bin/sh\n",
        "bin_dir=$(CDPATH= cd -- \"$(dirname -- \"$0\")\" && pwd -P)\n",
        "goroot=$(CDPATH= cd -- \"$bin_dir/..\" && pwd -P)\n",
        "if [ \"$1\" = \"env\" ] && [ \"$2\" = \"GOROOT\" ]; then\n",
        "  printf '%s\\n' \"$goroot\"\n",
        "  exit 0\n",
        "fi\n",
        "echo unexpected-args \"$@\" >&2\n",
        "exit 1\n",
    );
    let gofmt_script = "#!/bin/sh\necho gofmt-ran\n";
    let mut tar = tar::Builder::new(Vec::new());
    let mut append = |path: &str, mode: u32, contents: &[u8]| {
        let mut header = tar::Header::new_gnu();
        header.set_size(contents.len() as u64);
        header.set_mode(mode);
        tar.append_data(&mut header, path, contents).unwrap();
    };
    append("go/bin/go", 0o755, go_script.as_bytes());
    append("go/bin/gofmt", 0o755, gofmt_script.as_bytes());
    append("go/VERSION", 0o644, b"go1.23.12\n");
    append("go/pkg/tool/compile", 0o755, b"compiler");
    append("go/src/runtime/proc.go", 0o644, b"package runtime\n");
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder
        .write_all(&tar.into_inner().unwrap())
        .unwrap();
    let archive = encoder.finish().unwrap();

    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "");
    let mut server = mockito::Server::new();
    let download = server
        .mock("GET", "/dl/go1.23.12.tar.gz")
        .with_body(&archive)
        .expect(1)
        .create();
    fs::write(
        workspace.join("package.json"),
        json!({ "private": true, "devDependencies": { "go": "aqua:golang/go@go1.23.12" } })
            .to_string(),
    )
    .unwrap();
    let lockfile = json!({
        "lockfileVersion": "9.0",
        "settings": {
            "addMissingPeerTypes": true,
            "autoDedupe": true,
            "autoInstallPeers": true,
            "dedupeInjectedDeps": true,
            "excludeLinksFromLockfile": false,
            "linkWorkspacePackages": false,
        },
        "importers": {
            ".": {
                "devDependencies": {
                    "go": {
                        "specifier": "aqua:golang/go@go1.23.12",
                        "version": "aqua:golang/go@go1.23.12",
                    },
                },
            },
        },
        "packages": {
            "go@aqua:golang/go@go1.23.12": {
                "hasBin": true,
                "version": "go1.23.12",
                "resolution": {
                    "type": "variations",
                    "variants": [{
                        "targets": [{ "os": host_platform(), "cpu": host_arch() }],
                        "resolution": {
                            "type": "binary",
                            "archive": "tarball",
                            "url": format!("{}/dl/go1.23.12.tar.gz", server.url()),
                            "integrity": integrity_of(&archive),
                            "bin": { "go": "bin/go", "gofmt": "bin/gofmt" },
                        },
                    }],
                },
            },
        },
        "snapshots": { "go@aqua:golang/go@go1.23.12": {} },
    });
    fs::write(workspace.join("pnpm-lock.yaml"), serde_saphyr::to_string(&lockfile).unwrap())
        .unwrap();

    command(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();

    download.assert();
    let go_output = Command::new(workspace.join("node_modules/.bin/go"))
        .with_args(["env", "GOROOT"])
        .output()
        .unwrap();
    assert!(go_output.status.success(), "{go_output:?}");
    let goroot = String::from_utf8_lossy(&go_output.stdout).trim().to_string();
    let expected_root = fs::canonicalize(workspace.join("node_modules/.pnpm-tools/go")).unwrap();
    assert_eq!(Path::new(&goroot), expected_root);
    assert_eq!(fs::read_to_string(Path::new(&goroot).join("VERSION")).unwrap(), "go1.23.12\n");
    assert!(Path::new(&goroot).join("pkg/tool/compile").exists());
    assert!(Path::new(&goroot).join("src/runtime/proc.go").exists());

    let gofmt_output = Command::new(workspace.join("node_modules/.bin/gofmt")).output().unwrap();
    assert!(gofmt_output.status.success(), "{gofmt_output:?}");
    assert_eq!(String::from_utf8_lossy(&gofmt_output.stdout), "gofmt-ran\n");
}
