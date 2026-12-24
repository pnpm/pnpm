//! Single-project `pack` integration tests, covering the `beforePacking`
//! pnpmfile hook and the settings that suppress the pack lifecycle
//! scripts. For the hook: the published manifest a package is
//! packed with must reflect what the hook returns, exactly as pnpm's
//! `pnpm pack` / `pnpm publish` apply it. This is the mechanism the pnpm
//! CLI's own release relies on to strip its bundled dependency fields
//! from the published manifest (pnpm/pnpm#12955).

use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    diagnostics::assert_diagnostic_contains,
};
use serde_json::json;
use std::{
    fmt::Write,
    fs,
    path::Path,
};

mod output;
mod private_dependency;
mod publish_directory;
mod spec;

#[test]
fn pack_uses_embed_readme_and_manifest_obfuscation_settings() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "pkg",
            "version": "1.0.0",
            "scripts": { "prepublishOnly": "echo kept" },
        })
        .to_string(),
    )
    .unwrap();
    fs::write(workspace.join("README.md"), "# Packed README\n").unwrap();
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "embedReadme: true\nskipManifestObfuscation: true\n",
    )
    .unwrap();

    pacquet
        .with_arg("pack")
        .assert()
        .success();

    let manifest = read_manifest_from_tarball(&workspace.join("pkg-1.0.0.tgz"));
    assert_eq!(manifest["readme"], "# Packed README\n");
    assert_eq!(manifest["scripts"]["prepublishOnly"], "echo kept");

    drop(root);
}

#[test]
fn pack_writes_the_repository_url_that_pkg_fix_writes() {
    for repository in [
        json!("owner/repo"),
        json!("github:owner/repo"),
        json!({ "type": "git", "url": "github:owner/repo" }),
    ] {
        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
        let source_manifest =
            json!({ "name": "pkg", "version": "1.0.0", "repository": repository }).to_string();
        fs::write(workspace.join("package.json"), &source_manifest).unwrap();

        pacquet
            .with_arg("pack")
            .assert()
            .success();

        let manifest = read_manifest_from_tarball(&workspace.join("pkg-1.0.0.tgz"));
        assert_eq!(
            manifest["repository"],
            json!({ "type": "git", "url": "git+https://github.com/owner/repo.git" }),
            "repository: {repository}",
        );
        assert_eq!(
            fs::read_to_string(workspace.join("package.json")).unwrap(),
            source_manifest,
            "repository: {repository}",
        );

        drop(root);
    }
}

#[test]
fn packing_reuses_the_hooks_that_updated_config() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "pkg",
            "version": "1.0.0",
            "devDependencies": { "is-odd": "catalog:" },
        })
        .to_string(),
    )
    .expect("write package.json");
    fs::write(
        workspace.join(".pnpmfile.cjs"),
        r"module.exports = {
  hooks: {
    updateConfig (config) {
      config.catalogs = { default: { 'is-odd': '3.0.1' } }
      config.ignorePnpmfile = true
      return config
    },
    beforePacking (manifest) {
      manifest.packedByHook = true
      return manifest
    },
  },
}
",
    )
    .expect("write .pnpmfile.cjs");

    pacquet
        .with_arg("pack")
        .assert()
        .success();

    let manifest = read_manifest_from_tarball(&workspace.join("pkg-1.0.0.tgz"));
    assert_eq!(manifest["devDependencies"]["is-odd"], "3.0.1");
    assert_eq!(manifest["packedByHook"], json!(true));

    drop(root);
}

#[test]
fn external_lockfile_dir_supplies_packing_hooks() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "pkg",
            "version": "1.0.0",
            "dependencies": { "is-odd": "catalog:" },
        })
        .to_string(),
    )
    .expect("write package.json");
    fs::write(workspace.join("pnpm-workspace.yaml"), "lockfileDir: ..\n")
        .expect("write pnpm-workspace.yaml");
    fs::write(
        root.path().join(".pnpmfile.cjs"),
        r"module.exports = {
  hooks: {
    updateConfig (config) {
      config.catalogs = { default: { 'is-odd': '3.0.1' } }
      return config
    },
  },
}
",
    )
    .expect("write lockfile-root pnpmfile");

    pacquet
        .with_arg("pack")
        .assert()
        .success();

    let manifest = read_manifest_from_tarball(&workspace.join("pkg-1.0.0.tgz"));
    assert_eq!(manifest["dependencies"]["is-odd"], "3.0.1");

    drop(root);
}

#[test]
fn pack_installs_config_dependencies_before_loading_hooks() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(
        workspace.join("package.json"),
        json!({ "name": "pkg", "version": "1.0.0" }).to_string(),
    )
    .expect("write package.json");
    let workspace_yaml = workspace.join("pnpm-workspace.yaml");
    let mut settings = fs::read_to_string(&workspace_yaml).expect("read pnpm-workspace.yaml");
    settings.push_str("\nconfigDependencies:\n  '@pnpm/plugin-pnpmfile': 1.0.0\n");
    fs::write(workspace_yaml, settings).expect("write configDependencies");

    pacquet
        .with_env("PNPM_CONFIG_NPMRC_AUTH_FILE", workspace.join(".npmrc"))
        .with_arg("pack")
        .assert()
        .success();

    assert!(
        workspace.join("node_modules/.pnpm-config/@pnpm/plugin-pnpmfile/pnpmfile.cjs").is_file(),
        "pack must materialize config dependencies before loading their hooks",
    );

    drop((root, mock_instance));
}

/// A `beforePacking` hook that deletes `devDependencies` and stamps a
/// marker rewrites the manifest packed into the tarball.
#[test]
fn before_packing_hook_rewrites_the_packed_manifest() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "pkg",
            "version": "1.0.0",
            "devDependencies": { "internal-only": "1.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");
    fs::write(
        workspace.join(".pnpmfile.cjs"),
        r"module.exports = {
  hooks: {
    beforePacking (manifest) {
      delete manifest.devDependencies
      manifest.bin = 'cli.js'
      manifest.packedByHook = true
      return manifest
    },
  },
}
",
    )
    .expect("write .pnpmfile.cjs");
    let out = workspace.join("tarballs");
    fs::create_dir_all(&out).expect("create out dir");

    pacquet
        .with_arg("pack")
        .with_arg("--pack-destination")
        .with_arg(out.to_str().expect("utf8 out dir"))
        .assert()
        .success();

    let manifest = read_manifest_from_tarball(&out.join("pkg-1.0.0.tgz"));
    assert_eq!(manifest["bin"], json!({ "pkg": "cli.js" }));
    assert_eq!(manifest["packedByHook"], json!(true), "the hook's added field must be packed");
    assert!(
        manifest.get("devDependencies").is_none(),
        "the field the hook deleted must not be in the packed manifest",
    );

    drop(root);
}

#[test]
fn before_packing_must_return_a_valid_package_name() {
    for (change, code) in [
        ("delete pkg.name", "ERR_PNPM_MISSING_REQUIRED_FIELD"),
        ("pkg.name = 42", "ERR_PNPM_INVALID_PACKAGE_NAME"),
        ("pkg.name = 42; pkg.bin = 'cli.js'", "ERR_PNPM_INVALID_PACKAGE_NAME"),
    ] {
        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
        fs::write(workspace.join("package.json"), r#"{"name":"example","version":"1.0.0"}"#)
            .unwrap();
        fs::write(
            workspace.join(".pnpmfile.cjs"),
            format!("exports.hooks = {{ beforePacking(pkg) {{ {change}; return pkg }} }}"),
        )
        .unwrap();
        let output = pacquet
            .with_arg("pack")
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert_diagnostic_contains(&String::from_utf8_lossy(&output.stderr), code);
        drop(root);
    }
}

/// The workspace-root `.pnpmfile.cjs` applies to a `--filter`-selected
/// sub-package, the exact shape pnpm's `release.yml` drives with
/// `pn publish --filter=<pkg>`: the pnpmfile lives at the repo root while
/// the packed project is a nested workspace package.
#[test]
fn workspace_root_before_packing_hook_applies_to_a_filtered_package() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n")
        .expect("write pnpm-workspace.yaml");
    fs::write(
        workspace.join(".pnpmfile.cjs"),
        r"module.exports = {
  hooks: {
    beforePacking (manifest) {
      if (manifest.name === 'pkg') {
        delete manifest.dependencies
      }
      return manifest
    },
  },
}
",
    )
    .expect("write .pnpmfile.cjs");
    let pkg_dir = workspace.join("packages/pkg");
    fs::create_dir_all(&pkg_dir).expect("create package dir");
    fs::write(
        pkg_dir.join("package.json"),
        json!({
            "name": "pkg",
            "version": "1.0.0",
            "dependencies": { "left-pad": "1.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");
    let out = workspace.join("tarballs");
    fs::create_dir_all(&out).expect("create out dir");

    pacquet
        .with_arg("--filter")
        .with_arg("pkg")
        .with_arg("pack")
        .with_arg("--pack-destination")
        .with_arg(out.to_str().expect("utf8 out dir"))
        .assert()
        .success();

    let manifest = read_manifest_from_tarball(&out.join("pkg-1.0.0.tgz"));
    assert!(
        manifest.get("dependencies").is_none(),
        "the workspace-root pnpmfile's beforePacking hook must strip the sub-package's dependencies",
    );

    drop(root);
}

/// A recursive pack applies the workspace-root `beforePacking` hook to
/// every packed project. The hooks are loaded once and shared across
/// projects, so this also exercises the shared-worker path.
#[test]
fn recursive_pack_applies_before_packing_hook_to_every_project() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n")
        .expect("write pnpm-workspace.yaml");
    fs::write(
        workspace.join(".pnpmfile.cjs"),
        r"module.exports = {
  hooks: {
    beforePacking (manifest) {
      manifest.packedByHook = true
      return manifest
    },
  },
}
",
    )
    .expect("write .pnpmfile.cjs");
    for name in ["project-1", "project-2"] {
        let dir = workspace.join("packages").join(name);
        fs::create_dir_all(&dir).expect("create package dir");
        fs::write(
            dir.join("package.json"),
            json!({ "name": name, "version": "1.0.0" }).to_string(),
        )
        .expect("write package.json");
    }
    let out = workspace.join("tarballs");
    fs::create_dir_all(&out).expect("create out dir");

    pacquet
        .with_arg("-r")
        .with_arg("pack")
        .with_arg("--pack-destination")
        .with_arg(out.to_str().expect("utf8 out dir"))
        .assert()
        .success();

    for name in ["project-1", "project-2"] {
        let manifest = read_manifest_from_tarball(&out.join(format!("{name}-1.0.0.tgz")));
        assert_eq!(
            manifest["packedByHook"],
            json!(true),
            "the workspace-root beforePacking hook must run for {name}",
        );
    }

    drop(root);
}

#[test]
fn recursive_pack_serializes_projects_that_share_an_output_path() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n")
        .expect("write pnpm-workspace.yaml");
    fs::write(workspace.join("package.json"), json!({ "private": true }).to_string())
        .expect("write root package.json");
    let events = workspace.join("pack-events.txt");
    let events_json = serde_json::to_string(&events.to_string_lossy()).expect("encode events path");
    fs::write(
        workspace.join(".pnpmfile.cjs"),
        format!(
            r"const fs = require('fs')
module.exports = {{
  hooks: {{
    async beforePacking (manifest) {{
      fs.appendFileSync({events_json}, `${{manifest.name}}:start\n`)
      await new Promise(resolve => setTimeout(resolve, 200))
      fs.appendFileSync({events_json}, `${{manifest.name}}:end\n`)
      return manifest
    }},
  }},
}}
",
        ),
    )
    .expect("write pnpmfile");
    for name in ["project-1", "project-2"] {
        let dir = workspace.join("packages").join(name);
        fs::create_dir_all(&dir).expect("create package dir");
        fs::write(
            dir.join("package.json"),
            json!({
                "name": name,
                "version": "1.0.0",
            })
            .to_string(),
        )
        .expect("write package.json");
    }

    pacquet
        .with_arg("-r")
        .with_arg("pack")
        .with_arg("--out")
        .with_arg("artifact.tgz")
        .with_arg("--workspace-concurrency")
        .with_arg("2")
        .assert()
        .success();

    let events = fs::read_to_string(events).expect("read pack events");
    let events = events.lines().collect::<Vec<_>>();
    assert_eq!(events.len(), 4);
    for [start, end] in events.as_chunks::<2>().0 {
        let project = start.strip_suffix(":start").expect("start event");
        assert_eq!(*end, format!("{project}:end"));
    }
    assert!(workspace.join("artifact.tgz").exists());

    drop(root);
}

#[test]
fn recursive_pack_reports_results_in_dependency_order() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n")
        .expect("write pnpm-workspace.yaml");
    fs::write(workspace.join("package.json"), json!({ "private": true }).to_string())
        .expect("write root package.json");
    fs::write(
        workspace.join(".pnpmfile.cjs"),
        r"module.exports = {
  hooks: {
    async beforePacking (manifest) {
      await new Promise(resolve => setTimeout(resolve, manifest.name === 'project-1' ? 250 : 10))
      return manifest
    },
  },
}
",
    )
    .expect("write pnpmfile");
    for name in ["project-1", "project-2"] {
        let dir = workspace.join("packages").join(name);
        fs::create_dir_all(&dir).expect("create package dir");
        fs::write(
            dir.join("package.json"),
            json!({
                "name": name,
                "version": "1.0.0",
            })
            .to_string(),
        )
        .expect("write package.json");
    }

    let output = pacquet
        .with_arg("-r")
        .with_arg("pack")
        .with_arg("--out")
        .with_arg("%s.tgz")
        .with_arg("--workspace-concurrency")
        .with_arg("2")
        .with_arg("--json")
        .output()
        .expect("run recursive pack");
    assert!(
        output.status.success(),
        "recursive pack failed: {}",
        String::from_utf8_lossy(&output.stderr),
    );
    let results: serde_json::Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| {
            panic!(
                "parse recursive pack JSON: {error}; stdout={:?}; stderr={:?}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr),
            )
        });
    let names = results
        .as_array()
        .expect("recursive result array")
        .iter()
        .map(|result| result["name"].as_str().expect("result name"))
        .collect::<Vec<_>>();
    assert_eq!(names, ["project-1", "project-2"]);

    drop(root);
}

/// `--config.ignore-scripts=true` suppresses the pack lifecycle scripts
/// (pnpm/pnpm#13986).
#[test]
fn config_ignore_scripts_override_suppresses_prepack() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "pkg",
            "version": "1.0.0",
            "scripts": {
                "prepack": r#"node -e "require('fs').writeFileSync('prepack-ran.txt','ran')""#,
            },
        })
        .to_string(),
    )
    .expect("write package.json");
    let out = workspace.join("tarballs");
    fs::create_dir_all(&out).expect("create out dir");
    let marker = workspace.join("prepack-ran.txt");

    pacquet
        .with_arg("pack")
        .with_arg("--pack-destination")
        .with_arg(out.to_str().expect("utf8 out dir"))
        .assert()
        .success();
    assert!(marker.exists(), "prepack must run when nothing suppresses it");
    let tarball = out.join("pkg-1.0.0.tgz");
    fs::remove_file(&marker).expect("remove marker");
    fs::remove_file(&tarball).expect("remove the first tarball");

    let CommandTempCwd {
        pacquet: ignoring,
        root: ignoring_root,
        ..
    } = CommandTempCwd::init();
    ignoring
        .with_current_dir(&workspace)
        .with_arg("pack")
        .with_arg("--config.ignore-scripts=true")
        .with_arg("--pack-destination")
        .with_arg(out.to_str().expect("utf8 out dir"))
        .assert()
        .success();
    assert!(!marker.exists(), "--config.ignore-scripts=true must suppress prepack");
    assert!(tarball.exists(), "the tarball must still be packed");

    drop((root, ignoring_root));
}

/// `--ignore-pnpmfile` and `--ignore-scripts` let `pack` run on a
/// directory without executing any of its code (pnpm/pnpm#18132).
#[test]
fn ignore_flags_pack_without_running_project_code() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "pkg",
            "version": "1.0.0",
            "scripts": {
                "prepack": r#"node -e "require('fs').writeFileSync('prepack-ran.txt','ran')""#,
            },
        })
        .to_string(),
    )
    .expect("write package.json");
    fs::write(
        workspace.join(".pnpmfile.cjs"),
        "require('fs').writeFileSync('pnpmfile-ran.txt', 'ran')\nmodule.exports = { hooks: {} }\n",
    )
    .expect("write .pnpmfile.cjs");

    pacquet
        .with_arg("pack")
        .with_arg("--ignore-pnpmfile")
        .with_arg("--ignore-scripts")
        .assert()
        .success();

    assert!(workspace.join("pkg-1.0.0.tgz").exists(), "the tarball must be packed");
    assert!(
        !workspace.join("pnpmfile-ran.txt").exists(),
        "--ignore-pnpmfile must not load the pnpmfile",
    );
    assert!(!workspace.join("prepack-ran.txt").exists(), "--ignore-scripts must suppress prepack");

    let CommandTempCwd {
        pacquet: unflagged,
        root: unflagged_root,
        ..
    } = CommandTempCwd::init();
    unflagged
        .with_current_dir(&workspace)
        .with_arg("pack")
        .assert()
        .success();
    assert!(workspace.join("pnpmfile-ran.txt").exists(), "pack must load the pnpmfile by default");
    assert!(workspace.join("prepack-ran.txt").exists(), "pack must run prepack by default");

    drop((root, unflagged_root));
}

/// Extract `package/package.json` from a packed tarball.
fn read_manifest_from_tarball(tarball: &Path) -> serde_json::Value {
    use std::io::Read as _;

    let bytes = fs::read(tarball).expect("read tarball");
    let decoder = flate2::read::GzDecoder::new(bytes.as_slice());
    let mut archive = tar::Archive::new(decoder);
    for entry in archive.entries().expect("iterate tarball entries") {
        let mut entry = entry.expect("read tarball entry");
        if entry.path().expect("entry path") == Path::new("package/package.json") {
            let mut contents = String::new();
            entry.read_to_string(&mut contents).expect("read manifest");
            return serde_json::from_str(&contents).expect("parse manifest");
        }
    }
    panic!("package/package.json not found in {}", tarball.display());
}

#[cfg(unix)]
fn read_entry_mode_from_tarball(tarball: &Path, entry_path: &str) -> u32 {
    let bytes = fs::read(tarball).expect("read tarball");
    let decoder = flate2::read::GzDecoder::new(bytes.as_slice());
    let mut archive = tar::Archive::new(decoder);
    for entry in archive.entries().expect("iterate tarball entries") {
        let entry = entry.expect("read tarball entry");
        if entry.path().expect("entry path") == Path::new(entry_path) {
            return entry
                .header()
                .mode()
                .expect("read entry mode");
        }
    }
    panic!("{entry_path} not found in {}", tarball.display());
}

#[test]
#[cfg(unix)]
fn pack_preserves_on_disk_executable_file_permissions() {
    use std::os::unix::fs::PermissionsExt;

    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "pkg-exec",
            "version": "1.0.0",
            "files": ["scripts/run.sh", "index.js"],
        })
        .to_string(),
    )
    .unwrap();
    fs::create_dir_all(workspace.join("scripts")).unwrap();
    fs::write(workspace.join("scripts/run.sh"), "#!/bin/sh\necho hi\n").unwrap();
    fs::set_permissions(workspace.join("scripts/run.sh"), fs::Permissions::from_mode(0o755))
        .unwrap();
    fs::write(workspace.join("index.js"), "module.exports = 1;\n").unwrap();

    pacquet
        .with_arg("pack")
        .assert()
        .success();

    let tarball = workspace.join("pkg-exec-1.0.0.tgz");
    let script_mode = read_entry_mode_from_tarball(&tarball, "package/scripts/run.sh");
    assert_eq!(script_mode, 0o755);

    let js_mode = read_entry_mode_from_tarball(&tarball, "package/index.js");
    assert_eq!(js_mode, 0o644);

    drop(root);
}

#[test]
fn pack_json_preserves_lifecycle_streams_before_the_result() {
    assert_pack_json_lifecycle_streams(None, false, &[]);
}

#[test]
fn pack_json_preserves_lifecycle_streams_before_the_error() {
    for stage in ["prepack", "prepare", "postpack"] {
        assert_pack_json_lifecycle_streams(Some(stage), false, &[]);
    }
}

#[test]
fn recursive_pack_json_preserves_lifecycle_streams_before_the_error() {
    for stage in ["prepack", "prepare", "postpack"] {
        assert_pack_json_lifecycle_streams(Some(stage), true, &[]);
    }
}

fn assert_pack_json_lifecycle_streams(
    failing_stage: Option<&str>,
    recursive: bool,
    flags: &[&str],
) {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    if recursive {
        fs::write(workspace.join("pnpm-workspace.yaml"), "packages: []\n")
            .expect("write pnpm-workspace.yaml");
    }
    let stages = ["prepack", "prepare", "postpack"];
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "pack-json-streams",
            "version": "1.0.0",
            "scripts": {
                "prepack": "node lifecycle.cjs prepack",
                "prepare": "node lifecycle.cjs prepare",
                "postpack": "node lifecycle.cjs postpack",
            },
        })
        .to_string(),
    )
    .expect("write package.json");
    fs::write(
        workspace.join("lifecycle.cjs"),
        r"const stage = process.argv[2];
console.log(JSON.stringify({ error: { code: stage } }));
console.log(`${stage} stdout`);
console.error(`${stage} stderr`);
process.exitCode = stage === process.env.FAILING_STAGE ? 1 : 0;
",
    )
    .expect("write lifecycle script");

    let output = pacquet
        .with_args(["pack", "--json"])
        .with_args(flags)
        .with_args(recursive.then_some("--recursive"))
        .with_env("FAILING_STAGE", failing_stage.unwrap_or(""))
        .output()
        .expect("run pack --json");
    let stdout = String::from_utf8(output.stdout).expect("UTF-8 stdout");
    let stderr = String::from_utf8(output.stderr).expect("UTF-8 stderr");
    eprintln!("failing stage: {failing_stage:?}; stdout: {stdout}; stderr: {stderr}");
    assert_eq!(output.status.success(), failing_stage.is_none());
    let mut expected_stdout = String::new();
    let mut expected_stderr = String::new();
    for stage in stages {
        writeln!(expected_stdout, "{{\"error\":{{\"code\":\"{stage}\"}}}}\n{stage} stdout").expect(
            "write expected stdout",
        );
        writeln!(expected_stderr, "$ node lifecycle.cjs {stage}\n{stage} stderr").expect(
            "write expected stderr",
        );
        if Some(stage) == failing_stage {
            break;
        }
    }
    assert_eq!(stderr, expected_stderr);
    let result = stdout.strip_prefix(&expected_stdout).expect("lifecycle stdout precedes JSON");
    let result: serde_json::Value = serde_json::from_str(result).expect("final JSON result");
    if let Some(stage) = failing_stage {
        assert_eq!(result["error"]["code"], "ERR_PNPM_EXECUTOR_LIFECYCLE_SCRIPT_FAILED");
        let message = result["error"]["message"].as_str().expect("error message");
        assert!(
            message.contains(&format!("{stage}: `node lifecycle.cjs {stage}` exited with")),
            "{message}",
        );
    } else {
        assert_eq!(result["name"], "pack-json-streams");
        assert_eq!(result["version"], "1.0.0");
        assert!(workspace.join("pack-json-streams-1.0.0.tgz").is_file());
    }
    drop(root);
}

#[test]
fn pack_json_prints_structured_errors_without_lifecycle_scripts() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("package.json"), json!({ "name": "pack-json" }).to_string())
        .expect("write package.json");

    let output = pacquet
        .with_args(["pack", "--json"])
        .output()
        .expect("run pack --json");
    let stdout = String::from_utf8(output.stdout).expect("UTF-8 stdout");
    let stderr = String::from_utf8(output.stderr).expect("UTF-8 stderr");
    eprintln!("status: {}; stdout:\n{stdout}\nstderr:\n{stderr}", output.status);
    assert!(!output.status.success());
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        "{\n  \"error\": {\n    \"code\": \"ERR_PNPM_PACKAGE_VERSION_NOT_FOUND\",\n    \"message\": \"Package version is not defined in the package.json.\"\n  }\n}\n",
    );
    drop(root);
}

/// A `workspace:` peer is not installed into `node_modules`, so the
/// version comes from the workspace package itself. When that package
/// has no `version`, pack names the missing field.
#[test]
fn pack_reports_a_workspace_peer_without_a_version() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n")
        .expect("write pnpm-workspace.yaml");
    for (dir, manifest) in [
        (
            "packages/pkg-a",
            json!({
                "name": "pkg-a",
                "version": "1.0.0",
                "peerDependencies": { "pkg-b": "workspace:*" },
            }),
        ),
        ("packages/pkg-b", json!({ "name": "pkg-b" })),
    ] {
        let dir = workspace.join(dir);
        fs::create_dir_all(&dir).expect("create package dir");
        fs::write(dir.join("package.json"), manifest.to_string()).expect("write package.json");
    }

    let output = pacquet
        .with_args(["--filter", "pkg-a", "pack"])
        .output()
        .expect("run pack");
    let stderr = String::from_utf8(output.stderr).expect("UTF-8 stderr");
    assert!(!output.status.success(), "pack must fail:\n{stderr}");
    assert_diagnostic_contains(&stderr, "ERR_PNPM_CANNOT_RESOLVE_WORKSPACE_PROTOCOL");
    assert_diagnostic_contains(
        &stderr,
        r#"Cannot resolve workspace protocol of dependency "pkg-b" because its package.json has no "version" field."#,
    );
    assert_diagnostic_contains(&stderr, r#"Add a "version" field to the package.json of "pkg-b"."#);

    drop(root);
}

fn init_package_with_dotenv() -> CommandTempCwd<()> {
    let temp = CommandTempCwd::init();
    fs::write(
        temp.workspace.join("package.json"),
        json!({ "name": "pkg-with-dotenv", "version": "1.0.0" }).to_string(),
    )
    .expect("write package.json");
    fs::write(temp.workspace.join(".env"), "SECRET=1\n").expect("write .env");
    temp
}

#[test]
fn pack_warns_about_an_unlisted_dotenv_file() {
    let CommandTempCwd { pacquet, root, workspace, .. } = init_package_with_dotenv();

    let output = pacquet
        .with_arg("pack")
        .output()
        .expect("run pack");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("status: {}; stdout:\n{stdout}\nstderr:\n{stderr}", output.status);
    assert!(output.status.success());
    let combined = format!("{stdout}{stderr}");
    assert!(combined.contains("dotenv files that may contain secrets"));
    assert!(combined.contains("  .env\n"));
    assert!(workspace.join("pkg-with-dotenv-1.0.0.tgz").is_file());

    drop(root);
}

#[test]
fn pack_json_keeps_the_dotenv_warning_out_of_its_output() {
    let CommandTempCwd { pacquet, root, .. } = init_package_with_dotenv();

    let output = pacquet
        .with_args(["pack", "--json"])
        .output()
        .expect("run pack --json");
    let stdout = String::from_utf8(output.stdout).expect("UTF-8 stdout");
    let stderr = String::from_utf8(output.stderr).expect("UTF-8 stderr");
    eprintln!("status: {}; stdout:\n{stdout}\nstderr:\n{stderr}", output.status);
    assert!(output.status.success());
    assert_eq!(stderr, "");
    let result: serde_json::Value = serde_json::from_str(&stdout).expect("parse pack JSON");
    let files = result["files"].as_array().expect("files array");
    assert!(files.contains(&json!({ "path": ".env" })));

    drop(root);
}

/// `pnpm pack` reports itself to the lifecycle scripts it runs. pnpm 11 and
/// npm both export `npm_command`, so a `prepack` script that branches on the
/// variable behaves alike.
#[test]
fn pack_exports_the_command_to_lifecycle_scripts() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "pkg",
            "version": "1.0.0",
            "scripts": {
                "prepack":
                    r#"node -e "require('fs').writeFileSync('npm-command.txt', process.env.npm_command ?? 'unset')""#,
            },
        })
        .to_string(),
    )
    .expect("write package.json");
    let out = workspace.join("tarballs");
    fs::create_dir_all(&out).expect("create out dir");

    pacquet
        .with_arg("pack")
        .with_arg("--pack-destination")
        .with_arg(out.to_str().expect("utf8 out dir"))
        .assert()
        .success();

    let value =
        fs::read_to_string(workspace.join("npm-command.txt")).expect("read npm-command.txt");
    assert_eq!(value, "pack");

    drop(root);
}

#[test]
fn dry_run_json_reports_the_publish_transformed_manifest() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "pkg",
            "version": "1.0.0",
            "main": "./src/index.ts",
            "publishConfig": { "main": "./dist/index.js" },
            "scripts": { "build": "exit 0", "prepublishOnly": "exit 0" },
            "pnpm": { "overrides": { "is-positive": "1.0.0" } },
        })
        .to_string(),
    )
    .expect("write package.json");
    fs::write(workspace.join("README.md"), "# pkg").expect("write README.md");

    let output = pacquet
        .with_arg("pack")
        .with_arg("--dry-run")
        .with_arg("--json")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let result: serde_json::Value =
        serde_json::from_slice(&output).expect("parse pack --json output");
    let manifest = &result["manifest"];

    assert_eq!(manifest["main"], json!("./dist/index.js"), "publishConfig must be applied");
    assert!(manifest.get("publishConfig").is_none(), "publishConfig must be stripped");
    assert_eq!(manifest["scripts"], json!({ "build": "exit 0" }));
    assert!(manifest.get("pnpm").is_none(), "the pnpm field must be stripped");
    assert!(
        manifest.get("readme").is_none(),
        "the readme is registry metadata, not part of the packed manifest",
    );
    assert!(!workspace.join("pkg-1.0.0.tgz").exists(), "--dry-run must not write a tarball");

    drop(root);
}
