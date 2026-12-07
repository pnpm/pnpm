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

/// An empty binary `integrity` does not match the locked one.
#[tokio::test]
async fn binary_callback_refuses_an_integrity_that_holds_no_hash() {
    let store_tmp = tempfile::tempdir().unwrap();
    let mut config = pnpm_config::Config::new();
    config.store_dir = store_tmp.path().to_path_buf().into();
    let config: &'static pnpm_config::Config = Box::leak(Box::new(config));
    let http_client = pnpm_network::ThrottledClient::default();
    let locked: ssri::Integrity =
        "sha256-q80k8iD1xuGM3a48ipTFD+P7KQnhs4e5Blnos+dQpJM=".parse().unwrap();
    let download = pnpm_tarball::IngestTarballToStore {
        fetching: pnpm_tarball::ArchiveFetchOptions {
            http_client: &http_client,
            auth_headers: config.auth_headers.as_ref(),
            retry_opts: pnpm_tarball::RetryOpts { retries: 0, ..Default::default() },
            offline: true,
            tar_limits: pnpm_tarball::TarLimits::default(),
        },
        package: pnpm_tarball::TarballPackage {
            integrity_kind: pnpm_tarball::IntegrityKind::Resource,
            integrity: pnpm_checkable_integrity::CheckableIntegrity::new(&locked),
            unpacked_size: None,
            file_count: None,
            url: "https://example.invalid/tool",
            id: "tool@1.0.0",
        },
        store: pnpm_tarball::ArchiveStoreContext {
            dir: std::borrow::Cow::Borrowed(&config.store_dir),
            index: None,
            index_writer: None,
            verify_integrity: config.verify_store_integrity,
            strict_pkg_content_check: config.strict_store_pkg_content_check,
            verified_files_cache: pnpm_store_dir::SharedVerifiedFilesCache::default(),
            prefetched_cas_paths: None,
        },
        requester: "",
        ignore_file_pattern: None,
        progress_reported: None,
        store_projection: pnpm_tarball::ArchiveStoreProjection::RawArchive,
    };
    let git_source_cache = pnpm_git_fetcher::GitSourceCache::default();
    let native = super::NativeCallbacks {
        download: &download,
        lockfile_dir: store_tmp.path(),
        files: pnpm_directory_fetcher::CopyFiles::default(),
        settings: None,
        git_source_cache: &git_source_cache,
    };
    let (response, _receiver) = tokio::sync::oneshot::channel();
    let callback = pnpm_hooks::FetcherCallback {
        method: pnpm_hooks::FetcherMethod::Binary,
        resolution: serde_json::json!({
            "type": "binary",
            "url": "https://example.invalid/tool",
            "integrity": "",
            "bin": "bin/tool",
            "archive": "file",
        }),
        options: serde_json::json!({ "pkg": { "name": "tool", "version": "1.0.0" } }),
        response,
    };

    let error = super::native::fetch_binary::<pnpm_reporter::SilentReporter>(
        &native,
        &callback,
        &mut super::Verified::default(),
    )
    .await
    .expect_err("an integrity that holds no hash is refused");

    assert_eq!(error.code.as_deref(), Some("ERR_PNPM_TARBALL_INTEGRITY"), "{}", error.message);
}
