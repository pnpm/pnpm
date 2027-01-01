use pnpm_store_dir::StoreDir;

/// Remote archives need extraction even for a preview. Keep the configured
/// store available for offline lookups and isolate the extracted files.
pub(crate) struct PreviewStore {
    pub(crate) dir: StoreDir,
    _temp: tempfile::TempDir,
}

impl PreviewStore {
    pub(crate) fn archive_dir<'a>(
        preview: Option<&'a Self>,
        config: &'a pnpm_config::Config,
    ) -> &'a StoreDir {
        preview.map(|store| &store.dir).unwrap_or(&config.store_dir)
    }

    pub(crate) fn new() -> std::io::Result<Self> {
        let temp = tempfile::tempdir()?;
        Ok(Self { dir: temp.path().to_path_buf().into(), _temp: temp })
    }
}
