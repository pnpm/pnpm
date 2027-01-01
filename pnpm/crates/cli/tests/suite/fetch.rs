use crate::_utils::append_workspace_yaml_key;
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_store_dir::STORE_VERSION;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    command_env::CommandTestExt,
};
use std::{
    fs,
    path::Path,
    process::Command,
};

fn pnpm_at(workspace: &Path) -> Command {
    Command::cargo_bin("pnpm").expect("find the pnpm binary").with_current_dir(workspace)
}

/// Direct dependency from each group, so a test can assert which groups
/// the `--prod` / `--dev` flags fetch. Each is a leaf package (no
/// transitive deps), so it only ever reaches `node_modules` as that
/// group's direct dependency, never hoisted in on another's behalf.
const PROD_DEP: &str = "@pnpm.e2e/foo";
const DEV_DEP: &str = "@pnpm.e2e/bar";
const OPTIONAL_DEP: &str = "@pnpm.e2e/qar";

fn virtual_dep(workspace: &Path, name: &str) -> std::path::PathBuf {
    let slot = format!("{}@100.0.0", name.replace('/', "+"));
    workspace
        .join("node_modules/.pnpm")
        .join(slot)
        .join("node_modules")
        .join(name)
}

/// pnpm in `dir`, a directory without a `pnpm-workspace.yaml`, with the
/// virtual store [`virtual_dep`] reads.
fn fetch_at(dir: &Path) -> Command {
    pnpm_at(dir).with_env("PNPM_CONFIG_VIRTUAL_STORE_TYPE", "project")
}

fn assert_no_importer_links(workspace: &Path) {
    for name in [PROD_DEP, DEV_DEP, OPTIONAL_DEP] {
        assert!(
            !workspace
                .join("node_modules")
                .join(name)
                .exists(),
            "fetch must not create an importer link for {name}",
        );
    }
}

/// Write a manifest pinning one dependency per group, then materialize a
/// lockfile with `install --lockfile-only` (which resolves every group
/// without populating the store).
fn write_manifest_and_lockfile(workspace: &Path) {
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": { PROD_DEP: "100.0.0" },
            "devDependencies": { DEV_DEP: "100.0.0" },
            "optionalDependencies": { OPTIONAL_DEP: "100.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");

    pnpm_at(workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    assert!(workspace.join("pnpm-lock.yaml").exists(), "lockfile must exist after --lockfile-only");
}

#[test]
fn fetch_requires_existing_lockfile() {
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
            "dependencies": { PROD_DEP: "100.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");

    let output = pacquet
        .with_arg("fetch")
        .output()
        .expect("spawn pacquet fetch");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "fetch without lockfile must fail (stderr: {stderr})");
    assert!(
        stderr.contains("pnpm-lock.yaml"),
        "fetch must fail specifically because the lockfile is missing (stderr: {stderr})",
    );

    drop((root, mock_instance));
}

#[test]
fn fetch_populates_every_group_by_default() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { store_dir, mock_instance, .. } = npmrc_info;

    let config_path = workspace.join("pnpm-workspace.yaml");
    let fetch_config = fs::read(&config_path).unwrap();
    append_workspace_yaml_key(&workspace, "autoInstallPeers", false);
    write_manifest_and_lockfile(&workspace);
    fs::write(config_path, fetch_config).unwrap();
    let failure = pnpm_at(&workspace)
        .with_args([
            "install",
            "--frozen-lockfile",
            "--ignore-manifest-check",
            "--virtual-store-only",
        ])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&failure.get_output().stderr);
    assert!(stderr.contains("ERR_PNPM_LOCKFILE_CONFIG_MISMATCH"), "{stderr}");
    fs::remove_file(workspace.join("package.json")).unwrap();

    pnpm_at(&workspace)
        .with_arg("fetch")
        .assert()
        .success();

    assert!(store_dir.join(STORE_VERSION).exists(), "fetch must populate the store");
    assert!(virtual_dep(&workspace, PROD_DEP).exists(), "production dep must be fetched");
    assert!(virtual_dep(&workspace, DEV_DEP).exists(), "dev dep must be fetched");
    assert!(virtual_dep(&workspace, OPTIONAL_DEP).exists(), "optional dep must be fetched");
    assert_no_importer_links(&workspace);
    assert_eq!(
        pnpm_modules_yaml::read_modules_manifest::<pnpm_modules_yaml::Host>(&workspace.join(
            "node_modules"
        ),)
        .expect("read .modules.yaml")
        .expect("fetch must write .modules.yaml")
        .virtual_store_only,
        Some(true),
    );

    drop((root, mock_instance, store_dir));
}

#[test]
fn fetch_prod_keeps_optional_drops_dev() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_manifest_and_lockfile(&workspace);

    pnpm_at(&workspace)
        .with_args(["fetch", "--prod"])
        .assert()
        .success();

    assert!(
        virtual_dep(&workspace, PROD_DEP).exists(),
        "`fetch --prod` must fetch production deps",
    );
    assert!(
        virtual_dep(&workspace, OPTIONAL_DEP).exists(),
        "`fetch --prod` must still fetch optional deps (they follow production)",
    );
    assert!(!virtual_dep(&workspace, DEV_DEP).exists(), "`fetch --prod` must not fetch dev deps");
    assert_no_importer_links(&workspace);

    drop((root, mock_instance));
}

#[test]
fn fetch_dev_drops_prod_and_optional() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_manifest_and_lockfile(&workspace);

    pnpm_at(&workspace)
        .with_args(["fetch", "--dev"])
        .assert()
        .success();

    assert!(virtual_dep(&workspace, DEV_DEP).exists(), "`fetch --dev` must fetch dev deps");
    assert!(
        !virtual_dep(&workspace, PROD_DEP).exists(),
        "`fetch --dev` must not fetch production deps",
    );
    assert!(
        !virtual_dep(&workspace, OPTIONAL_DEP).exists(),
        "`fetch --dev` must not fetch the project's optional deps (they follow production)",
    );
    assert_no_importer_links(&workspace);

    drop((root, mock_instance));
}

#[test]
fn fetch_populates_the_global_virtual_store_without_importer_links() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { store_dir, mock_instance, .. } = npmrc_info;

    write_manifest_and_lockfile(&workspace);
    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let yaml = fs::read_to_string(&yaml_path)
        .expect("read pnpm-workspace.yaml")
        .replace("virtualStoreType: project", "virtualStoreType: global");
    fs::write(&yaml_path, yaml).expect("enable the global virtual store");

    pnpm_at(&workspace)
        .with_arg("fetch")
        .assert()
        .success();

    let gvs_root = store_dir.join(STORE_VERSION).join("links");
    assert!(gvs_root.is_dir(), "fetch must populate the global virtual store");
    assert!(
        gvs_root
            .join(PROD_DEP)
            .join("100.0.0")
            .is_dir(),
        "the production dependency must have a GVS version directory",
    );
    assert_no_importer_links(&workspace);

    drop((root, mock_instance));
}

/// `.pnp.cjs` is how a `PnP` project resolves, which makes it a
/// project-level artifact like the importer links `fetch` already skips.
/// Writing it would leave the project claiming to resolve out of a store
/// that `fetch` populated but never linked into.
///
/// `fetch` takes its linker from configuration rather than a flag, so
/// the linker is set in `pnpm-workspace.yaml`.
#[test]
fn fetch_under_pnp_does_not_write_the_loader() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { store_dir, mock_instance, .. } = npmrc_info;

    // Append rather than overwrite: the harness's own workspace manifest
    // carries `storeDir` / `cacheDir` / `registry`, and losing those
    // makes the store assertion below fail for an unrelated reason.
    let workspace_manifest = workspace.join("pnpm-workspace.yaml");
    let mut yaml = fs::read_to_string(&workspace_manifest).expect("read pnpm-workspace.yaml");
    yaml.push_str("nodeLinker: pnp\n");
    fs::write(&workspace_manifest, yaml).expect("write pnpm-workspace.yaml");

    write_manifest_and_lockfile(&workspace);
    pnpm_at(&workspace)
        .with_arg("fetch")
        .assert()
        .success();

    assert!(store_dir.join(STORE_VERSION).exists(), "fetch must still populate the store");
    assert!(
        !workspace.join(".pnp.cjs").exists(),
        "fetch must not write the PnP loader: it never linked the project",
    );

    drop((root, mock_instance, store_dir));
}

/// A dependency's lifecycle script resolves a sibling dependency's bin
/// through the per-slot `node_modules/.bin` the virtual store carries.
/// `fetch` runs those scripts, so it has to write those links even
/// though it materializes nothing importer-facing
/// ([pnpm/pnpm#14174](https://github.com/pnpm/pnpm/issues/14174)).
///
/// `@pnpm.e2e/pre-and-postinstall-scripts-example`'s postinstall opens
/// with `hello-world-js-bin`, the bin of its own dependency, and only
/// then writes its marker file.
#[test]
fn fetch_runs_a_build_script_that_calls_a_sibling_dependency_bin() {
    const BUILT_DEP: &str = "@pnpm.e2e/pre-and-postinstall-scripts-example";

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let workspace_manifest = workspace.join("pnpm-workspace.yaml");
    let yaml = fs::read_to_string(&workspace_manifest).expect("read pnpm-workspace.yaml");
    let yaml = format!("{yaml}allowBuilds:\n  '{BUILT_DEP}': true\n");
    fs::write(&workspace_manifest, yaml).expect("write pnpm-workspace.yaml");

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "dependencies": { BUILT_DEP: "1.0.0" } }).to_string(),
    )
    .expect("write package.json");
    pnpm_at(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    // The Docker "fetcher stage" shape the report used: the lockfile and
    // the workspace manifest, with no project manifest to import from.
    fs::remove_file(workspace.join("package.json")).expect("remove package.json");

    pnpm_at(&workspace)
        .with_arg("fetch")
        .assert()
        .success();

    let pkg_dir = workspace
        .join("node_modules/.pnpm")
        .join(format!("{}@1.0.0", BUILT_DEP.replace('/', "+")))
        .join("node_modules")
        .join(BUILT_DEP);
    assert!(
        pkg_dir.join("node_modules/.bin/hello-world-js-bin").exists(),
        "fetch must link the built package's dependency bins next to it",
    );
    assert!(
        pkg_dir.join("generated-by-postinstall.js").exists(),
        "the postinstall script must have run to completion",
    );

    drop((root, mock_instance));
}

/// Regression test for pnpm/pnpm#5268.
#[test]
fn fetch_fails_with_patch_not_found_when_a_patch_file_is_missing() {
    const PATCHED_DEP: &str = "@pnpm.e2e/console-log";
    const PATCH: &str = include_str!("../fixtures/patches/console-log-replace-1st-line.patch");

    for node_linker in ["isolated", "hoisted"] {
        let CommandTempCwd { root, workspace, npmrc_info, .. } =
            CommandTempCwd::init().add_mocked_registry();
        let AddMockedRegistry { mock_instance, .. } = npmrc_info;

        fs::create_dir_all(workspace.join("patches")).expect("create patches dir");
        fs::write(workspace.join("patches/console-log.patch"), PATCH).expect("write patch file");
        append_workspace_yaml_key(&workspace, "nodeLinker", format!(" {node_linker}"));
        append_workspace_yaml_key(
            &workspace,
            "patchedDependencies",
            format!("\n  '{PATCHED_DEP}': patches/console-log.patch"),
        );

        fs::write(
            workspace.join("package.json"),
            serde_json::json!({ "dependencies": { PATCHED_DEP: "1.0.0" } }).to_string(),
        )
        .expect("write package.json");
        pnpm_at(&workspace)
            .with_args(["install", "--lockfile-only"])
            .assert()
            .success();
        fs::remove_dir_all(workspace.join("patches")).expect("remove patches dir");

        let output = pnpm_at(&workspace)
            .with_arg("fetch")
            .output()
            .expect("run pnpm fetch");

        assert!(
            !output.status.success(),
            "fetch under {node_linker} must fail without the patch file",
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("ERR_PNPM_PATCH_NOT_FOUND"), "stderr: {stderr}");
        assert!(stderr.contains("Patch file not found"), "stderr: {stderr}");
        // miette wraps the report at the terminal width, splitting the temp path.
        let unwrapped: String = stderr
            .chars()
            .filter(|&c| !c.is_whitespace() && c != '│')
            .collect();
        assert!(unwrapped.contains("console-log.patch"), "stderr: {stderr}");

        drop((root, mock_instance));
    }
}

/// `nodeLinker: hoisted` has no virtual store, so `fetch` populates only the
/// CAS store and defers patching and dependency build scripts to the install
/// that materializes the hoisted tree
/// ([pnpm/pnpm#18037](https://github.com/pnpm/pnpm/issues/18037)).
#[test]
fn fetch_under_hoisted_defers_patches_and_builds_until_offline_install() {
    const PATCHED_DEP: &str = "@pnpm.e2e/console-log";
    const BUILT_DEP: &str = "@pnpm.e2e/pre-and-postinstall-scripts-example";
    const PATCH: &str = include_str!("../fixtures/patches/console-log-replace-1st-line.patch");

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { store_dir, mock_instance, .. } = npmrc_info;

    fs::create_dir_all(workspace.join("patches")).expect("create patches dir");
    fs::write(workspace.join("patches/console-log.patch"), PATCH).expect("write patch file");
    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let yaml = fs::read_to_string(&yaml_path)
        .expect("read pnpm-workspace.yaml")
        .replace("virtualStoreType: project", "virtualStoreType: global");
    fs::write(
        &yaml_path,
        format!(
            "{yaml}nodeLinker: hoisted\nallowBuilds:\n  '{BUILT_DEP}': true\npatchedDependencies:\n  '{PATCHED_DEP}': patches/console-log.patch\n",
        ),
    )
    .expect("write pnpm-workspace.yaml");

    let manifest = serde_json::json!({
        "dependencies": {
            PATCHED_DEP: "1.0.0",
            BUILT_DEP: "1.0.0",
        },
    })
    .to_string();
    fs::write(workspace.join("package.json"), &manifest).expect("write package.json");
    pnpm_at(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    fs::remove_file(workspace.join("package.json")).expect("remove package.json");

    pnpm_at(&workspace)
        .with_arg("fetch")
        .assert()
        .success();

    assert!(store_dir.join(STORE_VERSION).exists(), "fetch must populate the CAS store");
    assert!(
        !store_dir
            .join(STORE_VERSION)
            .join("links")
            .exists(),
        "hoisted fetch must not populate global virtual store links",
    );
    assert!(
        !workspace
            .join("node_modules")
            .join(PATCHED_DEP)
            .exists(),
        "hoisted fetch must not materialize project node_modules",
    );
    let modules_after_fetch = pnpm_modules_yaml::read_modules_manifest::<pnpm_modules_yaml::Host>(
        &workspace.join("node_modules"),
    )
    .expect("read .modules.yaml")
    .expect("fetch must write .modules.yaml");
    assert_eq!(modules_after_fetch.virtual_store_only, Some(true));
    assert_eq!(modules_after_fetch.hoisted_locations, None);

    fs::write(workspace.join("package.json"), &manifest).expect("restore package.json");

    pnpm_at(&workspace)
        .with_args(["install", "--offline", "--frozen-lockfile", "--config.frozen-store=true"])
        .assert()
        .success();

    let patched_index = fs::read_to_string(
        workspace
            .join("node_modules")
            .join(PATCHED_DEP)
            .join("index.js"),
    )
    .expect("read patched index.js");
    assert!(patched_index.contains("FIRST LINE"), "patched index.js: {patched_index}");
    assert!(
        workspace
            .join("node_modules")
            .join(BUILT_DEP)
            .join("generated-by-postinstall.js")
            .exists(),
        "offline install must run the approved postinstall script",
    );
    let modules_after_install =
        pnpm_modules_yaml::read_modules_manifest::<pnpm_modules_yaml::Host>(&workspace.join(
            "node_modules",
        ))
        .expect("read .modules.yaml")
        .expect("install must write .modules.yaml");
    assert_eq!(modules_after_install.virtual_store_only, None);
    assert!(modules_after_install.hoisted_locations.is_some());

    drop((root, mock_instance, store_dir));
}

#[test]
fn fetch_under_hoisted_preserves_existing_hoisted_locations_and_ignored_builds() {
    const BUILT_DEP: &str = "@pnpm.e2e/pre-and-postinstall-scripts-example";
    const BUILT_DEP_KEY: &str = "@pnpm.e2e/pre-and-postinstall-scripts-example@1.0.0";

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { store_dir, mock_instance, .. } = npmrc_info;

    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let base_yaml = fs::read_to_string(&yaml_path).expect("read pnpm-workspace.yaml");
    fs::write(&yaml_path, format!("{base_yaml}nodeLinker: hoisted\nstrictDepBuilds: false\n"))
        .expect("write pnpm-workspace.yaml");

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "dependencies": { BUILT_DEP: "1.0.0" } }).to_string(),
    )
    .expect("write initial package.json");
    pnpm_at(&workspace)
        .with_arg("install")
        .assert()
        .success();

    let modules_before_fetch = pnpm_modules_yaml::read_modules_manifest::<pnpm_modules_yaml::Host>(
        &workspace.join("node_modules"),
    )
    .expect("read .modules.yaml")
    .expect("install must write .modules.yaml");
    assert!(
        modules_before_fetch.hoisted_locations
            .as_ref()
            .is_some_and(|locations| locations.contains_key(BUILT_DEP_KEY)),
    );
    assert_eq!(
        modules_before_fetch.ignored_builds
            .as_ref()
            .map(|ignored| ignored
                .iter()
                .map(pnpm_modules_yaml::DepPath::as_str)
                .collect::<Vec<_>>()),
        Some(vec![BUILT_DEP_KEY]),
    );
    assert!(
        !workspace
            .join("node_modules")
            .join(BUILT_DEP)
            .join("generated-by-postinstall.js")
            .exists(),
    );

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                BUILT_DEP: "1.0.0",
                "is-positive": "1.0.0",
            },
        })
        .to_string(),
    )
    .expect("write updated package.json");
    pnpm_at(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    fs::write(
        &yaml_path,
        format!("{base_yaml}nodeLinker: hoisted\nallowBuilds:\n  '{BUILT_DEP}': true\n"),
    )
    .expect("approve build in pnpm-workspace.yaml");

    pnpm_at(&workspace)
        .with_arg("fetch")
        .assert()
        .success();

    assert!(!workspace.join("node_modules/is-positive").exists());
    assert!(
        !workspace
            .join("node_modules")
            .join(BUILT_DEP)
            .join("generated-by-postinstall.js")
            .exists(),
        "hoisted fetch must not build an existing package on disk",
    );
    let modules_after_fetch = pnpm_modules_yaml::read_modules_manifest::<pnpm_modules_yaml::Host>(
        &workspace.join("node_modules"),
    )
    .expect("read .modules.yaml")
    .expect("fetch must write .modules.yaml");
    assert_eq!(modules_after_fetch.hoisted_locations, modules_before_fetch.hoisted_locations);
    assert_eq!(modules_after_fetch.ignored_builds, modules_before_fetch.ignored_builds);

    pnpm_at(&workspace)
        .with_args(["install", "--offline", "--frozen-lockfile"])
        .assert()
        .success();

    assert!(workspace.join("node_modules/is-positive").exists());
    assert!(
        workspace
            .join("node_modules")
            .join(BUILT_DEP)
            .join("generated-by-postinstall.js")
            .exists(),
    );
    let modules_after_install =
        pnpm_modules_yaml::read_modules_manifest::<pnpm_modules_yaml::Host>(&workspace.join(
            "node_modules",
        ))
        .expect("read .modules.yaml")
        .expect("install must write .modules.yaml");
    assert!(
        modules_after_install.hoisted_locations
            .as_ref()
            .is_some_and(|locations| locations.contains_key("is-positive@1.0.0")),
    );
    assert_eq!(modules_after_install.ignored_builds, None);

    drop((root, mock_instance, store_dir));
}

/// An env document pinning pnpm 99.0.0, recorded as the bare `pnpm` package
/// without the platform packages its binary comes from.
const LOCKED_PNPM_ENV_DOCUMENT: &str = r"---
lockfileVersion: '9.0'

importers:

  .:
    configDependencies: {}
    packageManagerDependencies:
      pnpm:
        specifier: 99.0.0
        version: 99.0.0

packages:

  pnpm@99.0.0:
    resolution: {integrity: sha512-QVocwll0cx51RVwUaDcb50xapft2IbUNQFbSIkUWCfEUEvI/1gLmFp8eBgRmZB95hZfhvpYaEGiINqZ7FlaUmQ==}

snapshots:

  pnpm@99.0.0: {}
---
";

/// The lockfile-only directory `pnpm fetch` runs in: the lockfile carries
/// the env document pinning pnpm, and there is no project manifest.
fn write_lockfile_pinning_pnpm(workspace: &Path) {
    write_manifest_and_lockfile(workspace);
    fs::remove_file(workspace.join("package.json")).expect("remove package.json");
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let lockfile = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    fs::write(&lockfile_path, format!("{LOCKED_PNPM_ENV_DOCUMENT}{lockfile}"))
        .expect("write pnpm-lock.yaml");
}

/// The offline install that follows `pnpm fetch` switches to the pnpm the
/// lockfile pins, so fetch installs that pnpm into the store as well
/// (pnpm/pnpm#11808). The pin here names no platform binary, so the install
/// stops at the identity check, before anything is downloaded.
#[test]
fn fetch_installs_the_pnpm_the_lockfile_pins() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_lockfile_pinning_pnpm(&workspace);

    let output = pnpm_at(&workspace)
        .without_ambient_pnpm_config()
        .with_arg("fetch")
        .output()
        .expect("run pnpm fetch");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "fetch must try to install the pinned pnpm:\n{stderr}");
    assert!(stderr.contains("fetch pnpm v99.0.0, which the lockfile pins"), "{stderr}");
    assert!(stderr.contains("ERR_PNPM_PNPM_ENGINE_IDENTITY_UNVERIFIABLE"), "{stderr}");

    drop((root, mock_instance));
}

#[test]
fn fetch_leaves_the_pinned_pnpm_alone_when_version_switching_is_off() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_lockfile_pinning_pnpm(&workspace);

    pnpm_at(&workspace)
        .without_ambient_pnpm_config()
        .with_env("PNPM_CONFIG_MANAGE_PACKAGE_MANAGER_VERSIONS", "false")
        .with_arg("fetch")
        .assert()
        .success();
    assert!(virtual_dep(&workspace, PROD_DEP).exists(), "production dep must be fetched");

    drop((root, mock_instance));
}

#[test]
fn recursive_fetch_populates_dedicated_lockfiles_for_offline_install() {
    fetch_dedicated_lockfiles_for_offline_install(FetchSelection::All);
}

#[test]
fn filtered_fetch_populates_only_selected_dedicated_lockfiles() {
    fetch_dedicated_lockfiles_for_offline_install(FetchSelection::Filtered);
}

#[test]
fn recursive_fetch_respects_explicit_lockfile_dir() {
    fetch_dedicated_lockfiles_for_offline_install(FetchSelection::ExplicitLockfileDir);
}

#[derive(Clone, Copy)]
enum FetchSelection {
    All,
    Filtered,
    ExplicitLockfileDir,
}

fn fetch_dedicated_lockfiles_for_offline_install(selection: FetchSelection) {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::create_dir(workspace.join("lockfiles")).unwrap();
    append_workspace_yaml_key(&workspace, "packages", "[packages/*]");
    append_workspace_yaml_key(&workspace, "sharedWorkspaceLockfile", "false");
    fs::write(workspace.join("package.json"), r#"{"name":"root","private":true}"#).unwrap();
    for (name, dependency) in [("a", PROD_DEP), ("b", DEV_DEP)] {
        let project = workspace.join("packages").join(name);
        fs::create_dir_all(&project).unwrap();
        fs::write(
            project.join("package.json"),
            serde_json::json!({
                "name": name,
                "dependencies": { dependency: "100.0.0" },
            })
            .to_string(),
        )
        .unwrap();
    }
    let (selection_args, lockfile_args, expected_projects): (&[&str], &[&str], &[&str]) =
        match selection {
            FetchSelection::All => (&["-r"], &[], &["a", "b"]),
            FetchSelection::Filtered => (&["--filter", "a"], &[], &["a"]),
            FetchSelection::ExplicitLockfileDir => {
                (&["-r"], &["--config.lockfile-dir=lockfiles"], &["a", "b"])
            }
        };
    pnpm_at(&workspace)
        .with_args(["install", "--lockfile-only"])
        .with_args(lockfile_args)
        .with_arg("--store-dir")
        .with_arg(root.path().join("seed-store"))
        .assert()
        .success();
    for name in ["a", "b"] {
        assert_eq!(
            workspace
                .join("packages")
                .join(name)
                .join("pnpm-lock.yaml")
                .exists(),
            lockfile_args.is_empty(),
        );
    }
    let store = root.path().join("fetch-store");
    pnpm_at(&workspace)
        .with_args(selection_args)
        .with_arg("fetch")
        .with_args(lockfile_args)
        .with_arg("--store-dir")
        .with_arg(&store)
        .assert()
        .success();
    for (name, dependency) in [("a", PROD_DEP), ("b", DEV_DEP)] {
        let project = workspace.join("packages").join(name);
        assert_no_importer_links(&project);
        let target = if lockfile_args.is_empty() { project } else { workspace.join("lockfiles") };
        assert_eq!(virtual_dep(&target, dependency).exists(), expected_projects.contains(&name));
        assert_no_importer_links(&target);
    }
    pnpm_at(&workspace)
        .with_args(selection_args)
        .with_args(lockfile_args)
        .with_args(["install", "--offline", "--frozen-lockfile", "--store-dir"])
        .with_arg(&store)
        .assert()
        .success();
    drop((root, mock_instance));
}

#[test]
fn filtered_fetch_populates_only_selected_projects_of_shared_lockfile() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    append_workspace_yaml_key(&workspace, "packages", "[packages/*]");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "private": true,
            "dependencies": { OPTIONAL_DEP: "100.0.0" },
        })
        .to_string(),
    )
    .unwrap();
    for (name, dependency) in [("a", PROD_DEP), ("b", DEV_DEP)] {
        let project = workspace.join("packages").join(name);
        fs::create_dir_all(&project).unwrap();
        fs::write(
            project.join("package.json"),
            serde_json::json!({
                "name": name,
                "dependencies": { dependency: "100.0.0" },
            })
            .to_string(),
        )
        .unwrap();
    }
    pnpm_at(&workspace)
        .with_args(["install", "--lockfile-only", "--store-dir"])
        .with_arg(root.path().join("seed-store"))
        .assert()
        .success();
    let store = root.path().join("fetch-store");
    pnpm_at(&workspace)
        .with_args(["--filter", "a", "fetch", "--store-dir"])
        .with_arg(&store)
        .assert()
        .success();
    assert!(virtual_dep(&workspace, PROD_DEP).exists());
    assert!(!virtual_dep(&workspace, DEV_DEP).exists());
    // `--filter a install` also installs the workspace root, so its
    // offline run needs the root's packages.
    assert!(virtual_dep(&workspace, OPTIONAL_DEP).exists());
    assert_no_importer_links(&workspace.join("packages/a"));
    pnpm_at(&workspace)
        .with_args(["--filter", "a", "install", "--offline", "--frozen-lockfile", "--store-dir"])
        .with_arg(&store)
        .assert()
        .success();
    assert!(
        workspace
            .join("packages/a/node_modules")
            .join(PROD_DEP)
            .exists(),
    );
    drop((root, mock_instance));
}

/// `pnpm fetch` runs before the project sources are copied in, so a
/// package with a `directory` resolution has nothing to read yet. Fetch
/// skips it, still fetches its dependencies, and the offline install that
/// follows copies it from the restored source.
#[test]
fn fetch_skips_a_local_directory_dependency_whose_source_is_absent() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let local = workspace.join("local");
    fs::create_dir(&local).unwrap();
    let local_manifest = serde_json::json!({
        "name": "local",
        "version": "1.0.0",
        "dependencies": { PROD_DEP: "100.0.0" },
    })
    .to_string();
    fs::write(local.join("package.json"), &local_manifest).unwrap();
    let manifest = serde_json::json!({ "dependencies": { "local": "file:local" } }).to_string();
    fs::write(workspace.join("package.json"), &manifest).unwrap();
    pnpm_at(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    fs::remove_dir_all(&local).unwrap();
    fs::remove_file(workspace.join("package.json")).unwrap();

    let fetch = pnpm_at(&workspace)
        .with_args(["--reporter=ndjson", "fetch"])
        .assert()
        .success();
    let stderr = String::from_utf8_lossy(&fetch.get_output().stderr);
    assert!(
        stderr.contains("Skipping local dependency local@file:local (file: protocol)"),
        "{stderr}",
    );
    assert!(virtual_dep(&workspace, PROD_DEP).exists(), "its dependency must be fetched");
    assert!(!workspace.join("node_modules/.pnpm/local@file+local").exists());

    fs::create_dir(&local).unwrap();
    fs::write(local.join("package.json"), &local_manifest).unwrap();
    fs::write(workspace.join("package.json"), &manifest).unwrap();
    pnpm_at(&workspace)
        .with_args(["install", "--offline", "--frozen-lockfile"])
        .assert()
        .success();
    let installed = workspace.join("node_modules/local");
    assert_eq!(fs::read_to_string(installed.join("package.json")).unwrap(), local_manifest);
    assert!(
        workspace
            .join("node_modules/.pnpm/local@file+local/node_modules")
            .join(PROD_DEP)
            .exists(),
    );

    drop((root, mock_instance));
}

/// A filtered fetch merges its result into the current lockfile of an
/// earlier fetch. The dependencies of every project's skipped local
/// directory stay recorded, the selected project's and the others'.
#[test]
fn alternating_filtered_fetches_keep_the_dependencies_of_skipped_local_directories() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    append_workspace_yaml_key(&workspace, "packages", "[packages/*]");
    fs::write(workspace.join("package.json"), r#"{"name":"root","private":true}"#).unwrap();
    for (name, dependency) in [("a", PROD_DEP), ("b", DEV_DEP)] {
        write_project_with_local_directory(
            &workspace.join("packages").join(name),
            name,
            dependency,
        );
    }
    pnpm_at(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    pnpm_at(&workspace)
        .with_arg("fetch")
        .assert()
        .success();

    for project in ["a", "b", "a"] {
        pnpm_at(&workspace)
            .with_args(["--filter", project, "fetch"])
            .assert()
            .success();
        let current = fs::read_to_string(workspace.join("node_modules/.pnpm/lock.yaml")).unwrap();
        let document: serde_json::Value = serde_json::from_str(&current).unwrap();
        let snapshots = document["snapshots"].as_object().expect("a snapshots section");
        for dependency in [PROD_DEP, DEV_DEP] {
            assert!(
                snapshots.contains_key(&format!("{dependency}@100.0.0")),
                "after fetching {project}:\n{current}",
            );
            assert!(virtual_dep(&workspace, dependency).exists());
        }
    }
    drop((root, mock_instance));
}

/// A project depending on `<name>-local`, a local directory that depends
/// on `dependency`, and on a registry package of its own.
fn write_project_with_local_directory(project: &Path, name: &str, dependency: &str) {
    fs::create_dir_all(project.join("local")).unwrap();
    let local = format!("{name}-local");
    fs::write(
        project.join("package.json"),
        serde_json::json!({
            "name": name,
            "dependencies": { local.as_str(): "file:local", OPTIONAL_DEP: "100.0.0" },
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        project.join("local/package.json"),
        serde_json::json!({
            "name": local,
            "version": "1.0.0",
            "dependencies": { dependency: "100.0.0" },
        })
        .to_string(),
    )
    .unwrap();
}

/// Seed a workspace lockfile where `packages/a` depends on `packages/b`
/// (prod) and `packages/c` (dev), and copy only `pnpm-lock.yaml` and
/// `.npmrc` into `docker_dir` (no `package.json` files and no
/// `pnpm-workspace.yaml`).
fn seed_lockfile_only_workspace(root: &Path, workspace: &Path) -> std::path::PathBuf {
    append_workspace_yaml_key(workspace, "packages", "[packages/*]");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "private": true,
        })
        .to_string(),
    )
    .unwrap();
    let specs = [
        (
            "a",
            serde_json::json!({
                "name": "a",
                "dependencies": { PROD_DEP: "100.0.0", "b": "workspace:*" },
                "devDependencies": { "c": "workspace:*" },
            }),
        ),
        (
            "b",
            serde_json::json!({
                "name": "b",
                "dependencies": { DEV_DEP: "100.0.0" },
            }),
        ),
        (
            "c",
            serde_json::json!({
                "name": "c",
                "dependencies": { OPTIONAL_DEP: "100.0.0" },
            }),
        ),
    ];
    for (name, manifest) in specs {
        let project = workspace.join("packages").join(name);
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("package.json"), manifest.to_string()).unwrap();
    }
    pnpm_at(workspace)
        .with_args(["install", "--lockfile-only", "--store-dir"])
        .with_arg(root.join("seed-store"))
        .assert()
        .success();

    let docker_dir = root.join("lockfile-only");
    fs::create_dir_all(&docker_dir).unwrap();
    fs::copy(workspace.join("pnpm-lock.yaml"), docker_dir.join("pnpm-lock.yaml")).unwrap();
    fs::copy(workspace.join(".npmrc"), docker_dir.join(".npmrc")).unwrap();
    docker_dir
}

#[test]
fn filtered_fetch_without_manifests_resolves_path_and_graph_selectors() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let docker_dir = seed_lockfile_only_workspace(root.path(), &workspace);

    // 1. Direct path selector (`./packages/a`) fetches only `a`'s packages,
    //    without requiring any `package.json` or `pnpm-workspace.yaml`.
    let shallow_store = root.path().join("shallow-store");
    fetch_at(&docker_dir)
        .with_args(["--filter", "./packages/a", "fetch", "--store-dir"])
        .with_arg(&shallow_store)
        .assert()
        .success();
    assert!(virtual_dep(&docker_dir, PROD_DEP).exists());
    assert!(!virtual_dep(&docker_dir, DEV_DEP).exists());
    assert!(!virtual_dep(&docker_dir, OPTIONAL_DEP).exists());
    assert!(!docker_dir.join("package.json").exists());
    assert!(!docker_dir.join("packages").exists());

    // 2. `--filter-prod {packages/a}...` walks prod workspace edges (`a -> b`)
    //    from the lockfile and skips dev workspace edges (`a -> c`).
    fs::remove_dir_all(docker_dir.join("node_modules")).unwrap();
    let prod_store = root.path().join("prod-store");
    fetch_at(&docker_dir)
        .with_args(["--filter-prod", "{packages/a}...", "fetch", "--store-dir"])
        .with_arg(&prod_store)
        .assert()
        .success();
    assert!(virtual_dep(&docker_dir, PROD_DEP).exists());
    assert!(virtual_dep(&docker_dir, DEV_DEP).exists());
    assert!(!virtual_dep(&docker_dir, OPTIONAL_DEP).exists());

    // 3. `--filter {packages/a}...` walks both prod and dev workspace edges
    //    (`a -> b`, `a -> c`) and prepares the store for an offline install.
    fs::remove_dir_all(docker_dir.join("node_modules")).unwrap();
    let full_store = root.path().join("full-store");
    fetch_at(&docker_dir)
        .with_args(["--filter", "{packages/a}...", "fetch", "--store-dir"])
        .with_arg(&full_store)
        .assert()
        .success();
    assert!(virtual_dep(&docker_dir, PROD_DEP).exists());
    assert!(virtual_dep(&docker_dir, DEV_DEP).exists());
    assert!(virtual_dep(&docker_dir, OPTIONAL_DEP).exists());

    // A later offline install in the full workspace succeeds using that store.
    pnpm_at(&workspace)
        .with_args([
            "--filter",
            "{packages/a}...",
            "install",
            "--offline",
            "--frozen-lockfile",
            "--store-dir",
        ])
        .with_arg(&full_store)
        .assert()
        .success();
    assert!(
        workspace
            .join("packages/a/node_modules")
            .join(PROD_DEP)
            .exists(),
    );
    assert!(
        workspace
            .join("packages/b/node_modules")
            .join(DEV_DEP)
            .exists(),
    );
    assert!(
        workspace
            .join("packages/c/node_modules")
            .join(OPTIONAL_DEP)
            .exists(),
    );
    drop((root, mock_instance));
}

#[test]
fn filtered_fetch_without_manifests_honors_fail_if_no_match() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let docker_dir = seed_lockfile_only_workspace(root.path(), &workspace);

    let output = pnpm_at(&docker_dir)
        .with_args(["--filter", "./packages/missing", "--fail-if-no-match", "fetch"])
        .output()
        .expect("run pnpm fetch");
    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("No projects matched the filters"), "stdout:\n{stdout}");
    drop((root, mock_instance));
}

#[test]
fn filtered_fetch_warns_on_name_selector_without_manifests() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let docker_dir = seed_lockfile_only_workspace(root.path(), &workspace);

    let output = pnpm_at(&docker_dir)
        .with_args(["--filter", "a", "--no-fail-if-no-match", "fetch"])
        .output()
        .expect("run pnpm fetch");
    assert!(output.status.success());
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(
        combined.contains("Package-name filters require package.json files on disk"),
        "expected warning in output:\n{combined}",
    );
    assert!(!virtual_dep(&docker_dir, PROD_DEP).exists());
    drop((root, mock_instance));
}

#[test]
fn filtered_prod_fetch_without_manifests_combines_filter_prod_and_prod_flags() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    append_workspace_yaml_key(&workspace, "packages", "[packages/*]");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "private": true,
            "devDependencies": { OPTIONAL_DEP: "100.0.0" },
        })
        .to_string(),
    )
    .unwrap();
    let specs = [
        (
            "a",
            serde_json::json!({
                "name": "a",
                "dependencies": { PROD_DEP: "100.0.0", "b": "workspace:*" },
                "devDependencies": { OPTIONAL_DEP: "100.0.0", "c": "workspace:*" },
            }),
        ),
        (
            "b",
            serde_json::json!({
                "name": "b",
                "dependencies": { DEV_DEP: "100.0.0" },
                "devDependencies": { OPTIONAL_DEP: "100.0.0" },
            }),
        ),
        (
            "c",
            serde_json::json!({
                "name": "c",
                "dependencies": { OPTIONAL_DEP: "100.0.0" },
            }),
        ),
    ];
    for (name, manifest) in specs {
        let project = workspace.join("packages").join(name);
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("package.json"), manifest.to_string()).unwrap();
    }
    pnpm_at(&workspace)
        .with_args(["install", "--lockfile-only", "--store-dir"])
        .with_arg(root.path().join("seed-store"))
        .assert()
        .success();

    let docker_dir = root.path().join("lockfile-only");
    fs::create_dir_all(&docker_dir).unwrap();
    fs::copy(workspace.join("pnpm-lock.yaml"), docker_dir.join("pnpm-lock.yaml")).unwrap();
    fs::copy(workspace.join(".npmrc"), docker_dir.join(".npmrc")).unwrap();

    let store = root.path().join("prod-store");
    fetch_at(&docker_dir)
        .with_args(["--filter-prod", "{packages/a}...", "fetch", "--prod", "--store-dir"])
        .with_arg(&store)
        .assert()
        .success();

    assert!(virtual_dep(&docker_dir, PROD_DEP).exists());
    assert!(virtual_dep(&docker_dir, DEV_DEP).exists());
    assert!(!virtual_dep(&docker_dir, OPTIONAL_DEP).exists());

    pnpm_at(&workspace)
        .with_args([
            "--filter-prod",
            "{packages/a}...",
            "install",
            "--offline",
            "--frozen-lockfile",
            "--prod",
            "--store-dir",
        ])
        .with_arg(&store)
        .assert()
        .success();
    assert!(
        workspace
            .join("packages/a/node_modules")
            .join(PROD_DEP)
            .exists(),
    );
    assert!(
        workspace
            .join("packages/b/node_modules")
            .join(DEV_DEP)
            .exists(),
    );
    drop((root, mock_instance));
}

#[test]
fn filtered_fetch_with_manifests_passes_real_manifest_to_read_package_hook() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let _docker_dir = seed_lockfile_only_workspace(root.path(), &workspace);
    let marker = root.path().join("seen-names.txt");
    let marker_json = serde_json::to_string(&marker).unwrap();
    fs::write(
        workspace.join(".pnpmfile.mjs"),
        format!(
            "import fs from 'node:fs';\n\
             export const hooks = {{\n\
               readPackage(pkg) {{\n\
                 if (pkg.name) fs.appendFileSync({marker_json}, pkg.name + '\\n');\n\
                 return pkg;\n\
               }}\n\
             }};\n",
        ),
    )
    .unwrap();

    let store = root.path().join("hook-store");
    pnpm_at(&workspace)
        .with_args(["--filter", "./packages/a", "fetch", "--store-dir"])
        .with_arg(&store)
        .assert()
        .success();
    let seen = fs::read_to_string(&marker).expect("readPackage hook should record package names");
    assert!(seen.lines().any(|line| line == "a"), "expected package name `a` in:\n{seen}");
    drop((root, mock_instance));
}

#[test]
fn filtered_fetch_without_lockfile_preserves_unmatched_selector_behavior() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    append_workspace_yaml_key(&workspace, "packages", "[packages/*]");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "private": true,
            "dependencies": { PROD_DEP: "100.0.0" },
        })
        .to_string(),
    )
    .unwrap();
    let pkg_a = workspace.join("packages/a");
    fs::create_dir_all(&pkg_a).unwrap();
    fs::write(
        pkg_a.join("package.json"),
        serde_json::json!({ "name": "a", "dependencies": { PROD_DEP: "100.0.0" } }).to_string(),
    )
    .unwrap();

    pnpm_at(&workspace)
        .with_args(["--filter", "./packages/missing", "--no-fail-if-no-match", "fetch"])
        .assert()
        .success();

    let output = pnpm_at(&workspace)
        .with_args(["--filter", "./packages/missing", "--fail-if-no-match", "fetch"])
        .output()
        .expect("run pnpm fetch");
    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("No projects matched the filters"), "stdout:\n{stdout}");
    drop((root, mock_instance));
}

#[test]
fn filtered_fetch_with_partial_manifests_propagates_invalid_manifest_error() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let docker_dir = seed_lockfile_only_workspace(root.path(), &workspace);
    let pkg_a = docker_dir.join("packages/a");
    fs::create_dir_all(&pkg_a).unwrap();
    fs::write(pkg_a.join("package.json"), "{ invalid json").unwrap();

    let output = pnpm_at(&docker_dir)
        .with_args(["--filter", "./packages/a", "fetch"])
        .output()
        .expect("run pnpm fetch");
    assert!(!output.status.success());
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(
        combined.contains("ERR_PNPM_PACKAGE_MANIFEST_SERIALIZATION_ERROR"),
        "expected manifest serialization error code in output:\n{combined}",
    );
    drop((root, mock_instance));
}

#[test]
fn filtered_fetch_with_partial_manifests_omits_missing_projects_from_read_package_hook() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let docker_dir = seed_lockfile_only_workspace(root.path(), &workspace);
    fs::copy(workspace.join("package.json"), docker_dir.join("package.json")).unwrap();
    let pkg_a = docker_dir.join("packages/a");
    fs::create_dir_all(&pkg_a).unwrap();
    fs::copy(workspace.join("packages/a/package.json"), pkg_a.join("package.json")).unwrap();
    fs::write(
        docker_dir.join(".pnpmfile.mjs"),
        "export const hooks = {\n\
           readPackage(pkg) {\n\
             if (!pkg.name.startsWith('root') && !pkg.name.startsWith('a')) {\n\
               throw new Error('unexpected package: ' + pkg.name);\n\
             }\n\
             return pkg;\n\
           }\n\
         };\n",
    )
    .unwrap();

    let store = root.path().join("partial-hook-store");
    fetch_at(&docker_dir)
        .with_args(["--filter", "./packages/a", "fetch", "--store-dir"])
        .with_arg(&store)
        .assert()
        .success();
    assert!(virtual_dep(&docker_dir, PROD_DEP).exists());
    assert!(!virtual_dep(&docker_dir, DEV_DEP).exists());
    drop((root, mock_instance));
}
