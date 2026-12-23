use super::{
    gvs_root,
    pacquet,
    set_gvs_workspace_yaml,
};
use assert_cmd::assert::OutputAssertExt;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use std::{
    collections::BTreeMap,
    fs,
    path::{
        Path,
        PathBuf,
    },
    time::SystemTime,
};
use walkdir::WalkDir;

const BIN_PARENT: &str = "node_modules/@pnpm.e2e/hello-world-js-bin-parent";
const BUILT_PACKAGE: &str = "node_modules/@pnpm.e2e/pre-and-postinstall-scripts-example";

type SlotSnapshot = BTreeMap<PathBuf, (SystemTime, Option<PathBuf>)>;

fn snapshot(slot: &Path) -> SlotSnapshot {
    WalkDir::new(slot)
        .into_iter()
        .map(|entry| {
            let entry = entry.expect("walk slot");
            // Stat the path: on Windows a walk entry carries the times its
            // parent directory's index held when the walk listed it, and
            // NTFS updates those lazily.
            let modified = fs::symlink_metadata(entry.path())
                .expect("stat entry")
                .modified()
                .expect("read mtime");
            let target = entry
                .file_type()
                .is_symlink()
                .then(|| fs::canonicalize(entry.path()).expect("resolve slot link"));
            (entry.into_path(), (modified, target))
        })
        .collect()
}

#[test]
fn a_second_checkout_preserves_existing_slots_and_survives_removing_the_first() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let second = root.path().join("second");
    set_gvs_workspace_yaml(
        &workspace,
        "packages: ['provider']
injectWorkspacePackages: true
dedupeInjectedDeps: false
packageExtensions:
  'is-positive@1.0.0':
    peerDependencies:
      provider: '*'
patchedDependencies:
  '@pnpm.e2e/hello-world-js-bin@1.0.0': bin.patch
allowBuilds:
  '@pnpm.e2e/pre-and-postinstall-scripts-example': true
",
    );
    super::write_manifest(
        &workspace,
        &serde_json::json!({
            "provider": "workspace:1.0.0",
            "is-positive": "1.0.0",
            "@pnpm.e2e/hello-world-js-bin-parent": "1.0.0",
            "@pnpm.e2e/pre-and-postinstall-scripts-example": "1.0.0",
        }),
    );
    fs::create_dir(workspace.join("provider")).unwrap();
    fs::write(workspace.join("provider/package.json"), r#"{"name":"provider","version":"1.0.0"}"#)
        .unwrap();
    fs::write(workspace.join("provider/index.js"), "module.exports = 'first'").unwrap();
    fs::write(workspace.join("bin.patch"), "diff --git a/witness b/witness\nnew file mode 100644\n--- /dev/null\n+++ b/witness\n@@ -0,0 +1 @@\n+patched\n").unwrap();
    pnpm_fs::copy_dirent(&workspace, &second).unwrap();
    fs::write(second.join("provider/index.js"), "module.exports = 'second'").unwrap();

    pacquet(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let slots: Vec<_> = WalkDir::new(gvs_root(&npmrc_info.store_dir))
        .min_depth(4)
        .max_depth(4)
        .into_iter()
        .map(Result::unwrap)
        .map(walkdir::DirEntry::into_path)
        .collect();
    assert!(!slots.is_empty());
    let before: Vec<_> = slots
        .iter()
        .map(|slot| snapshot(slot))
        .collect();
    fs::copy(workspace.join("pnpm-lock.yaml"), second.join("pnpm-lock.yaml")).unwrap();
    pacquet(&second)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    for (slot, expected) in slots.iter().zip(before) {
        assert_eq!(snapshot(slot), expected, "second install changed {}", slot.display());
    }

    assert_eq!(
        fs::canonicalize(workspace.join(BIN_PARENT)).unwrap(),
        fs::canonicalize(second.join(BIN_PARENT)).unwrap(),
    );
    for entry in fs::read_dir(second.join(BIN_PARENT).join("node_modules/.bin")).unwrap() {
        let path = entry.unwrap().path();
        let shim = fs::read_to_string(&path).unwrap();
        super::assert_shim_omits_path(&shim, &workspace);
        super::assert_shim_omits_path(&shim, &second);
    }
    fs::remove_dir_all(&workspace).unwrap();
    fs::write(
        second.join("verify.cjs"),
        r"
const assert = require('node:assert/strict')
const { createRequire } = require('node:module')
const peer = createRequire(require.resolve('is-positive'))
assert.equal(peer.resolve('provider'), require.resolve('provider'))
assert.equal(peer('provider'), 'second')
const child = createRequire(require.resolve('@pnpm.e2e/hello-world-js-bin-parent/package.json'))
const witness = child.resolve('@pnpm.e2e/hello-world-js-bin/witness')
assert.equal(require('node:fs').readFileSync(witness, 'utf8'), 'patched\n')
",
    )
    .unwrap();
    pacquet(&second)
        .with_args(["exec", "node", "verify.cjs"])
        .assert()
        .success();
    let shim = second.join(BIN_PARENT).join("node_modules/.bin/hello-world-js-bin");
    let shim = if cfg!(windows) { shim.with_extension("cmd") } else { shim };
    let result = std::process::Command::new(shim)
        .with_current_dir(&second)
        .assert()
        .success();
    assert_eq!(String::from_utf8_lossy(&result.get_output().stdout).trim(), "Hello world!");
    assert!(
        second
            .join(BUILT_PACKAGE)
            .join("generated-by-postinstall.js")
            .is_file(),
    );
}

#[test]
fn upgrade_leaves_shims_in_legacy_slots_and_links_to_fresh_slots() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let store = super::gvs_root(&npmrc_info.store_dir);
    fs::create_dir_all(&store).unwrap();
    pnpm_fs::symlink_dir(&store, &workspace.join("shared-links")).unwrap();
    set_gvs_workspace_yaml(&workspace, "globalVirtualStoreDir: shared-links\n");
    super::write_manifest(
        &workspace,
        &serde_json::json!({
            "@pnpm.e2e/hello-world-js-bin-parent": "1.0.0",
        }),
    );
    pacquet(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let lock_path = workspace.join("pnpm-lock.yaml");
    let original = fs::read(&lock_path).unwrap();
    let mut legacy = super::read_lockfile(&lock_path);
    // The legacy slot identities omitted the shim format on every node.
    for package in legacy.packages
        .as_mut()
        .unwrap()
        .values_mut()
    {
        package.has_bin = None;
    }
    fs::write(&lock_path, serde_saphyr::to_string(&legacy).unwrap()).unwrap();
    pacquet(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    let package = workspace.join(BIN_PARENT);
    let old = fs::canonicalize(&package).unwrap();
    let bins = old.join("node_modules/.bin");
    fs::create_dir_all(&bins).unwrap();
    let stale = bins.join("hello-world-js-bin");
    fs::write(&stale, "old-checkout/../shared-store").unwrap();

    fs::write(&lock_path, original).unwrap();
    let mut state = pnpm_workspace_state::load_workspace_state(&workspace).unwrap().unwrap();
    state.settings.global_virtual_store_layout_version = Some(3);
    pnpm_workspace_state::update_workspace_state(&workspace, &state).unwrap();
    pacquet(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert_ne!(fs::canonicalize(&package).unwrap(), old);
    assert_eq!(fs::read_to_string(&stale).unwrap(), "old-checkout/../shared-store");
    let fresh = fs::read_to_string(package.join("node_modules/.bin/hello-world-js-bin")).unwrap();
    assert!(fresh.starts_with("#!"));
    super::assert_shim_omits_path(&fresh, &workspace);
    drop((root, npmrc_info));
}
