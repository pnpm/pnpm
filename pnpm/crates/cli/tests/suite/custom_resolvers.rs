//! Custom resolvers from a `.pnpmfile.cjs` `resolvers` export: chain
//! precedence over the built-in resolvers, `shouldRefreshResolution`
//! forcing re-resolution past the prefer-frozen fast path, and hook
//! failures aborting the install. Mirrors pnpm's
//! `installing/deps-installer/test/install/customResolvers.ts`.

#[cfg(unix)]
use crate::_utils::{
    terminal::Terminal,
    wait_for_child,
};
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    registry::TestRegistry,
};
use std::{
    fmt::Write as _,
    fs,
    path::{
        Path,
        PathBuf,
    },
    process::Command,
};
use tempfile::TempDir;

const LONG_RESOLVER_ERROR_URL: &str = "https://example.com/merge#%7B%22destination%22%3A%22MyVersionSet%2Fdevelopment%22%2C%22options%22%3A%7B%22add%22%3A%5B%22some-package-1.0%22%5D%7D%7D";

fn pnpm_at(workspace: &Path) -> Command {
    Command::cargo_bin("pnpm").expect("find the pnpm binary").with_current_dir(workspace)
}

fn write_manifest(workspace: &Path) {
    let manifest = serde_json::json!({
        "dependencies": {
            "@pnpm.e2e/dep-of-pkg-with-1-dep": "100.0.0",
        },
    });
    fs::write(workspace.join("package.json"), manifest.to_string()).expect("write package.json");
}

fn write_failing_resolver(workspace: &Path) {
    write_manifest(workspace);
    fs::write(
        workspace.join(".pnpmfile.cjs"),
        format!(
            "module.exports = {{ resolvers: [{{ canResolve () {{ throw new Error('lookup failed. Add it with this link: {LONG_RESOLVER_ERROR_URL}'); }}, resolve () {{}} }}] }}\n",
        ),
    )
    .expect("write failing resolver pnpmfile");
}

fn declare_pnpr_registry(workspace: &Path, registry_url: &str) {
    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut workspace_yaml = fs::read_to_string(&yaml_path).expect("read workspace yaml");
    write!(workspace_yaml, "\nregistries:\n  '{registry_url}':\n    serverType: pnpr\n").expect(
        "append registry declaration",
    );
    fs::write(&yaml_path, workspace_yaml).expect("write workspace yaml");
}

/// A resolver that claims `@pnpm.e2e/dep-of-pkg-with-1-dep` and resolves
/// it to `100.1.0`, a version the built-in npm resolver would never pick
/// for the exact `100.0.0` specifier, so its presence in the result
/// proves the custom resolver ran.
fn overriding_pnpmfile(registry_url: &str, should_refresh: &str) -> String {
    format!(
        r"module.exports = {{
  resolvers: [
    {{
      canResolve (wanted) {{
        return wanted.alias === '@pnpm.e2e/dep-of-pkg-with-1-dep';
      }},
      async resolve () {{
        const response = await fetch('{registry_url}@pnpm.e2e%2Fdep-of-pkg-with-1-dep');
        const meta = await response.json();
        const dist = meta.versions['100.1.0'].dist;
        return {{
          id: '@pnpm.e2e/dep-of-pkg-with-1-dep@100.1.0',
          resolution: {{ tarball: dist.tarball, integrity: dist.integrity }},
        }};
      }},
      shouldRefreshResolution () {{
        return {should_refresh};
      }},
    }},
  ],
}}
",
    )
}

/// `manifest` is optional in a resolver's result, so omitting it leaves
/// the fetched tarball as the only source of the package's own
/// dependencies.
fn manifest_less_pnpmfile(registry_url: &str) -> String {
    format!(
        r"module.exports = {{
  resolvers: [
    {{
      canResolve (wanted) {{
        return wanted.alias === '@pnpm.e2e/pkg-with-1-dep';
      }},
      async resolve () {{
        const response = await fetch('{registry_url}@pnpm.e2e%2Fpkg-with-1-dep');
        const meta = await response.json();
        const dist = meta.versions['100.0.0'].dist;
        return {{
          id: '@pnpm.e2e/pkg-with-1-dep@100.0.0',
          resolution: {{ tarball: dist.tarball, integrity: dist.integrity }},
        }};
      }},
    }},
  ],
}}
",
    )
}

/// Prepended to a pnpmfile `fetch` body so a test can count how often it ran.
const RECORD_FETCH: &str = r"require('node:fs').appendFileSync(require('node:path').join(__dirname, 'fetches.log'), 'fetch\n');";

fn fetch_count(workspace: &Path) -> usize {
    fs::read_to_string(workspace.join("fetches.log"))
        .expect("read fetches.log")
        .lines()
        .count()
}

fn installed_version(workspace: &Path) -> String {
    let manifest_path = workspace.join("node_modules/@pnpm.e2e/dep-of-pkg-with-1-dep/package.json");
    let manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(manifest_path).expect("read installed manifest"))
            .expect("parse installed manifest");
    manifest["version"]
        .as_str()
        .expect("version is a string")
        .to_string()
}

#[test]
fn custom_resolver_takes_precedence_over_builtin_resolvers() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_manifest(&workspace);
    fs::write(workspace.join(".pnpmfile.cjs"), overriding_pnpmfile(mock_instance.url(), "false"))
        .expect("write pnpmfile");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    assert_eq!(installed_version(&workspace), "100.1.0");
    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read lockfile");
    assert!(
        lockfile.contains("@pnpm.e2e/dep-of-pkg-with-1-dep@100.1.0"),
        "lockfile records the custom resolution: {lockfile}",
    );

    drop((root, mock_instance)); // cleanup
}

#[test]
fn should_refresh_resolution_forces_re_resolution_past_the_frozen_path() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_manifest(&workspace);
    // First install: the resolver implements only
    // `shouldRefreshResolution`, so it never joins the resolver chain
    // and the built-in npm resolver pins 100.0.0.
    fs::write(
        workspace.join(".pnpmfile.cjs"),
        "module.exports = { resolvers: [{ shouldRefreshResolution: () => false }] }\n",
    )
    .expect("write pnpmfile");
    pacquet
        .with_arg("install")
        .assert()
        .success();
    assert_eq!(installed_version(&workspace), "100.0.0");

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/dep-of-pkg-with-1-dep": ">=100.0.0 <101",
            },
        })
        .to_string(),
    )
    .expect("update dependency range");

    // Second install: the changed range still accepts the locked version,
    // so without the hook the install would keep that resolution.
    // `shouldRefreshResolution` returning true must force the
    // fresh-resolve path, where the custom resolver now overrides the
    // pinned version.
    fs::write(workspace.join(".pnpmfile.cjs"), overriding_pnpmfile(mock_instance.url(), "true"))
        .expect("rewrite pnpmfile");
    pnpm_at(&workspace)
        .with_arg("install")
        .assert()
        .success();

    assert_eq!(installed_version(&workspace), "100.1.0");
    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read lockfile");
    assert!(
        lockfile.contains("@pnpm.e2e/dep-of-pkg-with-1-dep@100.1.0"),
        "lockfile records the refreshed resolution: {lockfile}",
    );
    assert!(
        lockfile.contains(r#""specifier": ">=100.0.0 <101""#),
        "lockfile records the updated range: {lockfile}",
    );

    drop((root, mock_instance)); // cleanup
}

#[test]
fn failing_should_refresh_resolution_aborts_the_install() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_manifest(&workspace);
    fs::write(
        workspace.join(".pnpmfile.cjs"),
        "module.exports = { resolvers: [{ shouldRefreshResolution: () => false }] }\n",
    )
    .expect("write pnpmfile");
    pacquet
        .with_arg("install")
        .assert()
        .success();

    fs::write(
        workspace.join(".pnpmfile.cjs"),
        "module.exports = { resolvers: [{ shouldRefreshResolution () { throw new Error('refresh check crashed'); } }] }\n",
    )
    .expect("rewrite pnpmfile");

    let output = pnpm_at(&workspace)
        .with_arg("install")
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&output.get_output().stderr).into_owned();
    // miette wraps the report at the terminal width, and where the wrap
    // falls depends on the temp-dir path length in the message, so the
    // phrase is matched with the wrapping collapsed.
    let unwrapped = stderr
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(unwrapped.contains("refresh check crashed"), "stderr: {stderr}");

    drop((root, mock_instance)); // cleanup
}

#[test]
fn failing_custom_resolver_keeps_urls_intact_with_redirected_stderr() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_failing_resolver(&workspace);
    let output = pacquet
        .with_arg("install")
        .output()
        .expect("run install");

    assert!(!output.status.success(), "the resolver error must fail the install");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(LONG_RESOLVER_ERROR_URL), "stderr: {stderr}");

    drop((root, mock_instance));
}

#[cfg(unix)]
#[test]
fn failing_custom_resolver_keeps_urls_intact_in_a_terminal() {
    let CommandTempCwd { workspace, root, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_failing_resolver(&workspace);
    let mut terminal = Terminal::open();
    let mut child = terminal.spawn_foreground(pnpm_at(&workspace).with_arg("install"));
    let status = wait_for_child(&mut child);
    let output = terminal.captured_output();

    assert!(!status.success(), "the resolver error must fail the install");
    assert!(output.contains(LONG_RESOLVER_ERROR_URL), "terminal output: {output}");

    drop((root, mock_instance));
}

/// Port of upstream's `'custom resolver receives currentPkg on
/// subsequent installs'` (`installing/deps-installer/test/install/customResolvers.ts`).
///
/// The first install records the npm resolver's pick, a `Registry`
/// (`{integrity}`-only) lockfile entry. The second install is forced to
/// re-resolve via `shouldRefreshResolution`; the resolver must receive
/// that entry as `currentPkg` with the tarball URL re-derived from the
/// registry, and echoing it back must keep the pinned version.
#[test]
fn custom_resolver_receives_current_pkg_on_subsequent_installs() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_manifest(&workspace);
    declare_pnpr_registry(&workspace, mock_instance.url());
    // First install: the resolver claims nothing, so the npm resolver
    // pins 100.0.0 and the lockfile compacts it to `{integrity}`.
    fs::write(
        workspace.join(".pnpmfile.cjs"),
        "module.exports = { resolvers: [{ shouldRefreshResolution: () => false }] }\n",
    )
    .expect("write pnpmfile");
    pacquet
        .with_arg("install")
        .assert()
        .success();
    assert_eq!(installed_version(&workspace), "100.0.0");

    fs::write(
        workspace.join(".pnpmfile.cjs"),
        r"const fs = require('node:fs');
const path = require('node:path');
module.exports = {
  resolvers: [
    {
      canResolve (wanted) {
        return wanted.alias === '@pnpm.e2e/dep-of-pkg-with-1-dep';
      },
      resolve (wanted, opts) {
        fs.writeFileSync(path.join(opts.lockfileDir, 'resolver-opts.json'), JSON.stringify(opts));
        if (!opts.currentPkg) {
          throw new Error('expected currentPkg on the second install');
        }
        return { id: opts.currentPkg.id, resolution: opts.currentPkg.resolution };
      },
      shouldRefreshResolution: () => true,
    },
  ],
}
",
    )
    .expect("rewrite pnpmfile");
    pnpm_at(&workspace)
        .with_arg("install")
        .assert()
        .success();

    assert_eq!(installed_version(&workspace), "100.0.0", "echoing currentPkg keeps the pin");
    let opts: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(workspace.join("resolver-opts.json")).expect("resolver dumped opts"),
    )
    .expect("parse dumped opts");
    let current_pkg = &opts["currentPkg"];
    assert_eq!(current_pkg["id"], "@pnpm.e2e/dep-of-pkg-with-1-dep@100.0.0");
    assert_eq!(current_pkg["name"], "@pnpm.e2e/dep-of-pkg-with-1-dep");
    assert_eq!(current_pkg["version"], "100.0.0");
    // The on-disk entry is `{integrity}`-only; the payload must carry
    // the tarball URL re-derived from the registry, like pnpm's
    // `pkgSnapshotToResolution`.
    let tarball = current_pkg["resolution"]["tarball"].as_str().expect("derived tarball URL");
    assert!(tarball.ends_with("/@pnpm.e2e/dep-of-pkg-with-1-dep@100.0.0"), "got: {tarball}");
    assert!(
        current_pkg["resolution"]["integrity"].is_string(),
        "the recorded integrity carries over: {current_pkg}",
    );

    drop((root, mock_instance)); // cleanup
}

/// Regression test for pnpm/pnpm#15000.
#[test]
fn custom_resolver_without_a_manifest_installs_the_package_with_its_dependencies() {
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
        serde_json::json!({
            "dependencies": { "@pnpm.e2e/pkg-with-1-dep": "100.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");
    fs::write(workspace.join(".pnpmfile.cjs"), manifest_less_pnpmfile(mock_instance.url()))
        .expect("write pnpmfile");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let dependency = workspace.join(
        "node_modules/.pnpm/@pnpm.e2e+pkg-with-1-dep@100.0.0/node_modules/@pnpm.e2e/dep-of-pkg-with-1-dep",
    );
    assert!(dependency.is_dir(), "the resolved package's own dependency is installed");

    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read lockfile");
    assert!(
        lockfile.contains("@pnpm.e2e/dep-of-pkg-with-1-dep@100.1.0"),
        "the lockfile records the dependency read from the tarball: {lockfile}",
    );

    drop((root, mock_instance)); // cleanup
}

#[test]
fn custom_resolver_local_tarball_without_manifest_installs_dependencies() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let manifest = serde_json::json!({
        "name": "custom-local", "version": "1.0.0",
        "dependencies": {"@pnpm.e2e/dep-of-pkg-with-1-dep": "100.1.0"},
    });
    let body = pnpm_testing_utils_registry::fixtures::tarball_with_manifest(&manifest);
    fs::create_dir_all(workspace.join("vendor")).unwrap();
    fs::write(workspace.join("vendor/package.tgz"), &body).unwrap();
    fs::write(workspace.join("package.json"), r#"{"dependencies":{"custom-local":"1.0.0"}}"#)
        .unwrap();
    let resolution = serde_json::json!({
        "tarball": "file:./vendor/package.tgz",
        "integrity": pnpm_testing_utils_registry::fixtures::sha512_integrity(&body),
    });
    fs::write(
        workspace.join(".pnpmfile.cjs"),
        format!(
            r"
module.exports = {{ resolvers: [{{
  canResolve: wanted => wanted.alias === 'custom-local',
  resolve: () => ({{ id: 'custom-local@1.0.0', resolution: {resolution} }}),
}}] }};
",
        ),
    )
    .unwrap();
    pacquet
        .with_arg("install")
        .assert()
        .success();
    pnpm_at(&workspace).with_args(["exec", "node", "-e",
        "console.log(require(require.resolve('@pnpm.e2e/dep-of-pkg-with-1-dep/package.json', { paths: [require.resolve('custom-local/package.json')] })).version)"])
        .assert().success().stdout("100.1.0\n");
    drop((root, mock_instance));
}

/// A custom resolution records no location, so only the fetcher that claims it
/// can reach the archive the package's own dependencies are declared in.
/// Regression test for pnpm/pnpm#15552.
#[test]
fn custom_typed_resolver_without_manifest_installs_dependencies() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let manifest = serde_json::json!({
        "name": "custom-typed", "version": "1.0.0",
        "dependencies": {"@pnpm.e2e/dep-of-pkg-with-1-dep": "100.1.0"},
    });
    let body = pnpm_testing_utils_registry::fixtures::tarball_with_manifest(&manifest);
    fs::create_dir_all(workspace.join("vendor")).unwrap();
    fs::write(workspace.join("vendor/package.tgz"), &body).unwrap();
    fs::write(workspace.join("package.json"), r#"{"dependencies":{"custom-typed":"1.0.0"}}"#)
        .unwrap();
    declare_pnpr_registry(&workspace, mock_instance.url());
    let integrity = pnpm_testing_utils_registry::fixtures::sha512_integrity(&body);
    let resolution = serde_json::json!({
        "type": "custom:vendored", "name": "custom-typed", "version": "1.0.0",
        "integrity": integrity,
    });
    fs::write(
        workspace.join(".pnpmfile.cjs"),
        format!(
            r"
module.exports = {{
  resolvers: [{{
    canResolve: wanted => wanted.alias === 'custom-typed',
    resolve: () => ({{ id: 'custom-typed@1.0.0', resolution: {resolution} }}),
  }}],
  fetchers: [{{
    canFetch: (id, resolution) => {{
      // hook-local scratch, not a lockfile field
      resolution._localCache = process.cwd() + '/.cache/' + id;
      return resolution.type === 'custom:vendored';
    }},
    fetch: (cafs, resolution, opts, fetchers) => {{
      {RECORD_FETCH}
      return fetchers.localTarball(
        cafs,
        {{ tarball: 'file:./vendor/package.tgz', integrity: '{integrity}' }},
        opts,
      );
    }},
  }}],
}};
",
        ),
    )
    .unwrap();
    pacquet
        .with_args(["install", "--ignore-scripts"])
        .assert()
        .success();
    let dependency_version = |workspace: &Path| {
        pnpm_at(workspace).with_args(["exec", "node", "-e",
            "console.log(require(require.resolve('@pnpm.e2e/dep-of-pkg-with-1-dep/package.json', { paths: [require.resolve('custom-typed/package.json')] })).version)"])
            .assert().success().stdout("100.1.0\n");
    };
    dependency_version(&workspace);
    assert_eq!(fetch_count(&workspace), 1);

    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read lockfile");
    // The resolution stays the resolver's, so the lockfile keeps naming no
    // location and the same fetcher claims it on the next install. A field the
    // fetcher's `canFetch` left behind is the fetcher's, not the resolver's,
    // and committing it would make the lockfile machine-dependent.
    assert!(
        lockfile.contains(r#""type": "custom:vendored""#) && !lockfile.contains(r#""tarball":"#),
        "the custom resolution is recorded verbatim: {lockfile}",
    );
    assert!(
        !lockfile.contains("_localCache"),
        "no scratch field from canFetch reaches the lockfile: {lockfile}",
    );

    // A frozen install has only the lockfile to work from, so an empty snapshot
    // recorded above would silently install the package without its dependency.
    fs::remove_dir_all(workspace.join("node_modules")).unwrap();
    pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile", "--ignore-scripts"])
        .assert()
        .success();
    dependency_version(&workspace);

    drop((root, mock_instance));
}

/// A fetcher that hands a custom resolution back to the registry names only
/// the integrity. The archive to read the package's dependencies from is then
/// the registry tarball of the package the resolver's id names.
#[test]
fn custom_resolution_delegated_to_the_registry_installs_dependencies() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let registry_url = mock_instance.url();
    fs::write(
        workspace.join("package.json"),
        r#"{"dependencies":{"@pnpm.e2e/pkg-with-1-dep":"100.0.0"}}"#,
    )
    .unwrap();
    fs::write(
        workspace.join(".pnpmfile.cjs"),
        format!(
            r"
module.exports = {{
  resolvers: [{{
    canResolve: wanted => wanted.alias === '@pnpm.e2e/pkg-with-1-dep',
    async resolve () {{
      const response = await fetch('{registry_url}@pnpm.e2e%2Fpkg-with-1-dep');
      const dist = (await response.json()).versions['100.0.0'].dist;
      return {{
        id: '@pnpm.e2e/pkg-with-1-dep@100.0.0',
        resolution: {{ type: 'custom:registry', integrity: dist.integrity }},
      }};
    }},
  }}],
  fetchers: [{{
    canFetch: (id, resolution) => resolution.type === 'custom:registry',
    fetch: (cafs, resolution) => {{
      {RECORD_FETCH}
      return {{ delegate: {{ integrity: resolution.integrity }} }};
    }},
  }}],
}};
",
        ),
    )
    .unwrap();
    pacquet
        .with_args(["install", "--ignore-scripts"])
        .assert()
        .success();
    let dependency_version = |workspace: &Path| {
        pnpm_at(workspace).with_args(["exec", "node", "-e",
            "console.log(require(require.resolve('@pnpm.e2e/dep-of-pkg-with-1-dep/package.json', { paths: [require.resolve('@pnpm.e2e/pkg-with-1-dep/package.json')] })).version)"])
            .assert().success().stdout("100.1.0\n");
    };
    dependency_version(&workspace);
    assert_eq!(fetch_count(&workspace), 1);

    fs::remove_dir_all(workspace.join("node_modules")).unwrap();
    pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile", "--ignore-scripts"])
        .assert()
        .success();
    dependency_version(&workspace);

    // `--offline` refuses every tarball download, so a fresh resolve can only
    // read the delegated archive from the store. The resolver's own metadata
    // request is the hook's, which the setting does not govern.
    fs::remove_dir_all(workspace.join("node_modules")).unwrap();
    fs::remove_file(workspace.join("pnpm-lock.yaml")).unwrap();
    pnpm_at(&workspace)
        .with_args(["install", "--offline", "--ignore-scripts"])
        .assert()
        .success();
    dependency_version(&workspace);

    drop((root, mock_instance));
}

#[test]
fn custom_resolver_git_subdirectory_installs_its_manifest_and_dependencies() {
    assert_git_subdirectory_install(
        "return { delegate: { ...resolution, tarball: 'file:./repo.tgz' } };",
    );
}

#[test]
fn custom_resolver_git_subdirectory_installs_custom_fetched_files() {
    assert_git_subdirectory_install(
        "return fetchers.localTarball(cafs, { ...resolution, tarball: 'file:./repo.tgz' }, opts);",
    );
}

/// The resolver claims `/packages/foo`, but a delegate can name another
/// directory of the same archive, and the package is then installed from that
/// one.
#[test]
fn custom_resolver_git_delegate_to_another_subdirectory_installs_that_subdirectory() {
    let (root, workspace, mock_instance) = install_git_subdirectory(
        "return { delegate: { ...resolution, tarball: 'file:./repo.tgz', path: '/packages/bar' } };",
    );
    assert!(workspace.join("node_modules/custom-git/bar.js").is_file());
    assert!(!workspace.join("node_modules/custom-git/index.js").exists());
    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read lockfile");
    eprintln!("lockfile:\n{lockfile}");
    assert!(!lockfile.contains("dep-of-pkg-with-1-dep"));
    drop((root, mock_instance));
}

fn assert_git_subdirectory_install(fetch_body: &str) {
    let (root, workspace, mock_instance) = install_git_subdirectory(fetch_body);
    let installed: serde_json::Value = serde_json::from_slice(
        &fs::read(workspace.join("node_modules/custom-git/package.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(installed["name"], "custom-git");
    assert!(workspace.join("node_modules/custom-git/index.js").is_file());
    assert!(!workspace.join("node_modules/custom-git/excluded.txt").exists());
    pnpm_at(&workspace).with_args(["exec", "node", "-e",
        "console.log(require(require.resolve('@pnpm.e2e/dep-of-pkg-with-1-dep/package.json', { paths: [require.resolve('custom-git/package.json')] })).version)"])
        .assert().success().stdout("100.1.0\n");
    assert_eq!(fetch_count(&workspace), 1);
    drop((root, mock_instance));
}

fn install_git_subdirectory(fetch_body: &str) -> (TempDir, PathBuf, TestRegistry) {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let manifest = serde_json::json!({
        "name": "custom-git", "version": "1.0.0", "files": ["index.js"],
        "dependencies": {"@pnpm.e2e/dep-of-pkg-with-1-dep": "100.1.0"},
    })
    .to_string();
    let body = pnpm_testing_utils_registry::fixtures::tarball_entries(&[
        ("repo/package.json", br#"{"name":"archive-root","version":"1.0.0"}"#),
        ("repo/packages/foo/package.json", manifest.as_bytes()),
        ("repo/packages/foo/index.js", b"module.exports = 42;"),
        ("repo/packages/foo/excluded.txt", b"must not be installed"),
        ("repo/packages/bar/package.json", br#"{"name":"custom-git","version":"1.0.0"}"#),
        ("repo/packages/bar/bar.js", b"module.exports = 'bar';"),
    ]);
    fs::write(workspace.join("repo.tgz"), &body).unwrap();
    fs::write(workspace.join("package.json"), r#"{"dependencies":{"custom-git":"1.0.0"}}"#)
        .unwrap();
    let resolution = serde_json::json!({
        "tarball": "https://codeload.github.com/example/repo/tar.gz/0123456789abcdef0123456789abcdef01234567",
        "integrity": pnpm_testing_utils_registry::fixtures::sha512_integrity(&body),
        "path": "/packages/foo",
        "gitHosted": true,
    });
    fs::write(
        workspace.join(".pnpmfile.cjs"),
        format!(
            r"
module.exports = {{
  resolvers: [{{
    canResolve: wanted => wanted.alias === 'custom-git',
    resolve: () => ({{ id: 'custom-git@1.0.0', resolution: {resolution} }}),
  }}],
  fetchers: [{{
    canFetch: (id, resolution) => resolution.gitHosted === true,
    async fetch(cafs, resolution, opts, fetchers) {{ {RECORD_FETCH} {fetch_body} }},
  }}],
}};
",
        ),
    )
    .unwrap();
    pacquet
        .with_args(["install", "--ignore-scripts"])
        .assert()
        .success();
    (root, workspace, mock_instance)
}

/// A custom resolution's integrity is opaque to pnpm's own verification, but
/// it still tells a repeat install whether the slot holds the resolved bytes.
/// Regression test for pnpm/pnpm#15670.
#[test]
fn changed_custom_resolution_integrity_re_imports_the_package() {
    assert_changed_custom_integrity_reinstalls(false);
}

/// A global-virtual-store slot is named by a hash of the package id, so a
/// custom integrity has to be part of that id for the new bytes to get a
/// slot of their own (pnpm/pnpm#15670).
#[test]
fn changed_custom_resolution_integrity_re_imports_the_package_into_the_global_virtual_store() {
    assert_changed_custom_integrity_reinstalls(true);
}

fn assert_changed_custom_integrity_reinstalls(global_virtual_store: bool) {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let serve_payload = |payload: &[u8]| {
        let body = pnpm_testing_utils_registry::fixtures::tarball_entries(&[
            ("package/package.json", br#"{"name":"dep-a","version":"1.0.0"}"#),
            ("package/payload.txt", payload),
        ]);
        fs::write(workspace.join("served.tgz"), body).unwrap();
    };
    fs::write(workspace.join("package.json"), r#"{"dependencies":{"dep-a":"1.0.0"}}"#).unwrap();
    crate::_utils::append_workspace_yaml_key(&workspace, "optimisticRepeatInstall", false);
    if global_virtual_store {
        crate::_utils::enable_gvs_in_workspace_yaml(&workspace, "");
    }
    fs::write(
        workspace.join(".pnpmfile.cjs"),
        r"
const crypto = require('crypto');
const fs = require('fs');
const path = require('path');
const served = path.join(__dirname, 'served.tgz');
const integrity = () => 'sha512-' + crypto.createHash('sha512').update(fs.readFileSync(served)).digest('base64');
module.exports = {
  resolvers: [{
    canResolve: wanted => wanted.alias === 'dep-a',
    resolve: () => ({
      id: 'dep-a@1.0.0',
      manifest: { name: 'dep-a', version: '1.0.0' },
      resolution: { type: 'custom:served', integrity: integrity() },
    }),
    shouldRefreshResolution: (depPath, snapshot) => snapshot.resolution.integrity !== integrity(),
  }],
  fetchers: [{
    canFetch: (id, resolution) => resolution.type === 'custom:served',
    fetch: (cafs, resolution, opts, fetchers) =>
      fetchers.localTarball(cafs, { tarball: 'file:' + served, integrity: integrity() }, opts),
  }],
};
",
    )
    .unwrap();
    let installed_payload =
        || fs::read_to_string(workspace.join("node_modules/dep-a/payload.txt")).unwrap();

    serve_payload(b"V1");
    pacquet
        .with_args(["install", "--ignore-scripts"])
        .assert()
        .success();
    assert_eq!(installed_payload(), "V1");

    serve_payload(b"V2");
    pnpm_at(&workspace)
        .with_args(["install", "--ignore-scripts"])
        .assert()
        .success();
    assert_eq!(installed_payload(), "V2");

    drop((root, mock_instance));
}

/// Writes a project whose range dependency on `a` a custom resolver links to
/// `../a`, a directory outside the workspace.
fn write_link_resolver(root: &Path, workspace: &Path) {
    fs::create_dir_all(root.join("a")).expect("create linked directory");
    fs::write(root.join("a/package.json"), r#"{"name":"a","version":"1.0.0"}"#)
        .expect("write linked manifest");
    fs::write(workspace.join("package.json"), r#"{"dependencies":{"a":"^1.0.0"}}"#)
        .expect("write package.json");
    fs::write(
        workspace.join(".pnpmfile.cjs"),
        r"
const path = require('node:path');
module.exports = { resolvers: [{
  canResolve: wanted => wanted.alias === 'a' && wanted.injected === null && wanted.prevSpecifier === null,
  resolve: (wanted, opts) => opts.currentPkg !== null ? {} : ({
    id: 'link:../a',
    resolution: { type: 'directory', directory: path.resolve(__dirname, '../a') },
  }),
}] };
",
    )
    .expect("write pnpmfile");
}

/// Regression test for pnpm/pnpm#18758.
#[test]
fn frozen_install_accepts_a_link_the_custom_resolver_returned() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_link_resolver(root.path(), &workspace);

    pacquet
        .with_arg("install")
        .assert()
        .success();
    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read lockfile");
    assert!(
        lockfile.contains(r#""version": "link:../a""#),
        "lockfile records the link: {lockfile}",
    );
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");

    pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert!(workspace.join("node_modules/a/package.json").exists());

    drop((root, mock_instance)); // cleanup
}

#[test]
fn frozen_install_accepts_a_link_the_custom_resolver_returned_for_a_catalog_range() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_link_resolver(root.path(), &workspace);
    fs::write(workspace.join("package.json"), r#"{"dependencies":{"a":"catalog:"}}"#)
        .expect("write package.json");
    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut workspace_yaml = fs::read_to_string(&yaml_path).expect("read workspace yaml");
    workspace_yaml.push_str("\ncatalog:\n  a: ^1.0.0\n");
    fs::write(&yaml_path, workspace_yaml).expect("write workspace yaml");
    let pnpmfile_path = workspace.join(".pnpmfile.cjs");
    let pnpmfile = fs::read_to_string(&pnpmfile_path).expect("read pnpmfile");
    let range_only = pnpmfile.replace(
        "wanted.alias === 'a'",
        "wanted.alias === 'a' && wanted.bareSpecifier === '^1.0.0'",
    );
    fs::write(&pnpmfile_path, range_only).expect("write pnpmfile");

    pacquet
        .with_arg("install")
        .assert()
        .success();
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");

    pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert!(workspace.join("node_modules/a/package.json").exists());

    drop((root, mock_instance)); // cleanup
}

#[test]
fn frozen_install_accepts_a_link_the_custom_resolver_returned_for_a_workspace_project() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_link_resolver(root.path(), &workspace);
    fs::write(workspace.join("package.json"), r#"{"name":"root","private":true}"#)
        .expect("write root package.json");
    fs::create_dir_all(workspace.join("app")).expect("create project directory");
    fs::write(
        workspace.join("app/package.json"),
        r#"{"name":"app","dependencies":{"a":"^1.0.0"}}"#,
    )
    .expect("write project package.json");
    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut workspace_yaml = fs::read_to_string(&yaml_path).expect("read workspace yaml");
    workspace_yaml.push_str("\npackages:\n  - app\n");
    fs::write(&yaml_path, workspace_yaml).expect("write workspace yaml");
    let pnpmfile_path = workspace.join(".pnpmfile.cjs");
    let pnpmfile = fs::read_to_string(&pnpmfile_path).expect("read pnpmfile");
    fs::write(&pnpmfile_path, pnpmfile.replace("'link:../a'", "'link:../../a'"))
        .expect("write pnpmfile");

    pacquet
        .with_arg("install")
        .assert()
        .success();
    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read lockfile");
    assert!(
        lockfile.contains(r#""version": "link:../../a""#),
        "lockfile records the link: {lockfile}",
    );
    fs::remove_dir_all(workspace.join("app/node_modules")).expect("remove node_modules");

    pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert!(workspace.join("app/node_modules/a/package.json").exists());

    drop((root, mock_instance)); // cleanup
}

#[test]
fn frozen_install_rejects_a_link_the_custom_resolver_did_not_return() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_link_resolver(root.path(), &workspace);
    fs::create_dir_all(root.path().join("b")).expect("create other directory");
    fs::write(root.path().join("b/package.json"), r#"{"name":"a","version":"1.0.0"}"#)
        .expect("write other manifest");

    pacquet
        .with_arg("install")
        .assert()
        .success();
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let lockfile = fs::read_to_string(&lockfile_path).expect("read lockfile");
    fs::write(&lockfile_path, lockfile.replace("link:../a", "link:../b")).expect("edit lockfile");
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");

    let output = pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .output()
        .expect("run pnpm install");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("ERR_PNPM_LOCAL_SUBDEP_NOT_ALLOWED"), "stderr: {stderr}");

    drop((root, mock_instance)); // cleanup
}

/// Writes a project whose range dependency on `a` a custom resolver resolves
/// to the directory `../a`, outside the workspace.
fn write_directory_resolver(root: &Path, workspace: &Path) {
    fs::create_dir_all(root.join("a")).expect("create resolved directory");
    fs::write(root.join("a/package.json"), r#"{"name":"a","version":"1.0.0"}"#)
        .expect("write resolved manifest");
    fs::write(workspace.join("package.json"), r#"{"dependencies":{"a":"^1.0.0"}}"#)
        .expect("write package.json");
    fs::write(
        workspace.join(".pnpmfile.cjs"),
        r"
module.exports = { resolvers: [{
  canResolve: wanted => wanted.alias === 'a',
  resolve: () => ({
    id: 'a@file:../a',
    resolution: { type: 'directory', directory: '../a' },
    manifest: { name: 'a', version: '1.0.0' },
  }),
}] };
",
    )
    .expect("write pnpmfile");
}

#[test]
fn frozen_install_accepts_a_directory_the_custom_resolver_returned() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_directory_resolver(root.path(), &workspace);

    pacquet
        .with_arg("install")
        .assert()
        .success();
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");

    pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert!(workspace.join("node_modules/a/package.json").exists());

    drop((root, mock_instance)); // cleanup
}

/// The lockfile entry of a resolver-returned directory is compared with the
/// directory's manifest, as it is for a `file:` specifier.
#[test]
fn frozen_install_rejects_a_directory_snapshot_that_differs_from_its_manifest() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_directory_resolver(root.path(), &workspace);

    pacquet
        .with_arg("install")
        .assert()
        .success();
    fs::create_dir_all(root.path().join("b")).expect("create other directory");
    fs::write(root.path().join("b/package.json"), r#"{"name":"b","version":"1.0.0"}"#)
        .expect("write other manifest");
    fs::write(
        root.path().join("a/package.json"),
        r#"{"name":"a","version":"1.0.0","dependencies":{"b":"file:../b"}}"#,
    )
    .expect("edit resolved manifest");
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");

    let output = pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .output()
        .expect("run pnpm install");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("ERR_PNPM_OUTDATED_LOCKFILE"), "stderr: {stderr}");

    drop((root, mock_instance)); // cleanup
}
