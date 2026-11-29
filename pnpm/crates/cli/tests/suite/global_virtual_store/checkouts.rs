use super::{
    CommandExtra,
    CommandTempCwd,
    fs,
    gvs_root,
    pacquet,
    set_gvs_workspace_yaml,
};
use assert_cmd::assert::OutputAssertExt;
use std::{
    collections::BTreeMap,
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
            let modified = entry
                .metadata()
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
    pacquet(&second)
        .with_args(["exec", "hello-world-js-bin"])
        .assert()
        .success();
    assert!(
        second
            .join(BUILT_PACKAGE)
            .join("generated-by-postinstall.js")
            .is_file(),
    );
}
