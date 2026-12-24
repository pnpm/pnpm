use super::pacquet;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use serde_json::json;
use std::fs;

/// JSON is valid JSON5 and valid YAML, so only the basename differs.
#[test]
fn why_names_dependents_and_their_ranges_from_any_manifest_format() {
    for basename in ["package.json", "package.json5", "package.yaml"] {
        let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
        for (dir, manifest) in [
            (
                "",
                json!({
                    "name": "project",
                    "version": "2.0.0",
                    "dependencies": { "parent": "file:parent" },
                }),
            ),
            (
                "parent",
                json!({
                    "name": "parent",
                    "version": "1.0.0",
                    "dependencies": { "child": "file:../child" },
                }),
            ),
            ("child", json!({ "name": "child", "version": "3.0.0" })),
        ] {
            let dir = workspace.join(dir);
            fs::create_dir_all(&dir).expect("create the directory");
            fs::write(dir.join(basename), manifest.to_string()).expect("write the manifest");
        }
        let install = pacquet(&workspace, ["install"]).output().expect("run pnpm install");
        assert!(install.status.success(), "{basename}: {install:?}");

        let output = pacquet(&workspace, ["why", "child", "--json"]).output().expect("run why");
        assert!(output.status.success(), "{basename}: {output:?}");
        let trees: serde_json::Value =
            serde_json::from_slice(&output.stdout).expect("parse why --json");
        dbg!(basename, &trees);
        assert_eq!(
            trees[0]["dependents"],
            json!([{
                "name": "parent",
                "version": "",
                "requires": "file:../child",
                "dependents": [{
                    "name": "project",
                    "version": "2.0.0",
                    "requires": "file:parent",
                    "depField": "dependencies",
                }],
            }]),
        );
        drop(root);
    }
}
