use super::NativeFetcherResult;
use std::{
    collections::HashMap,
    fs,
};

#[test]
fn alternate_manifests_supply_custom_fetcher_metadata_and_bins() {
    for (manifest_name, manifest_contents) in [
        (
            "package.json5",
            "{ name: 'custom-package', version: '1.0.0', bin: { custom: 'bin/cli.js' }, scripts: { install: 'node install.js' } }",
        ),
        (
            "package.yaml",
            "name: custom-package\nversion: 1.0.0\nbin:\n  custom: bin/cli.js\nscripts:\n  install: node install.js\n",
        ),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let manifest_path = directory.path().join(manifest_name);
        fs::write(&manifest_path, manifest_contents).unwrap();
        let bin_path = directory.path().join("bin/cli.js");
        fs::create_dir(bin_path.parent().unwrap()).unwrap();
        fs::write(&bin_path, "#!/usr/bin/env node\n").unwrap();
        let files_map = pnpm_fs::cas_paths_from_paths(HashMap::from([
            (manifest_name.to_string(), manifest_path),
            ("bin/cli.js".to_string(), bin_path),
        ]));

        let result = NativeFetcherResult::from_files(files_map, None);

        assert_eq!(
            result.manifest
                .as_deref()
                .and_then(|manifest| manifest.get("name"))
                .and_then(serde_json::Value::as_str),
            Some("custom-package"),
        );
        assert!(result.requires_build);
        assert_eq!(result.bins.as_ref().unwrap()["custom"].path, "bin/cli.js");
    }
}
