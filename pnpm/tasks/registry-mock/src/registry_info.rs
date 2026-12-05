use crate::{
    MockInstanceOptions,
    port_to_url::{
        npm_registry_url,
        port_to_url,
    },
    process_kill::kill_process_by_pid,
};
use pipe_trait::Pipe;
use serde::{
    Deserialize,
    Serialize,
};
use std::{
    env::temp_dir,
    fs,
    io::ErrorKind,
    mem::forget,
    path::{
        Path,
        PathBuf,
    },
    sync::LazyLock,
};
use sysinfo::{
    Pid,
    Signal,
};

/// Information of a spawned mocked registry server instance.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryInfo {
    pub port: u16,
    pub pid: u32,
}

impl RegistryInfo {
    /// The npm registry URL, with a trailing `/`.
    #[must_use]
    pub fn url(&self) -> String {
        npm_registry_url(&port_to_url(self.port))
    }
}

/// Manage a single shared mocked registry server instance that is spawned by
/// the CLI command.
#[derive(Debug, Serialize, Deserialize)]
pub struct PreparedRegistryInfo {
    pub info: RegistryInfo,
}

impl PreparedRegistryInfo {
    fn path() -> &'static Path {
        static PATH: LazyLock<PathBuf> =
            LazyLock::new(|| temp_dir().join("pnpm-registry-mock-prepared-registry-info.json"));
        PATH.as_path()
    }

    /// The record a build that used the `pacquet` prefix wrote, so `end()` can
    /// also stop a registry launched before the rename.
    fn legacy_path() -> &'static Path {
        static PATH: LazyLock<PathBuf> =
            LazyLock::new(|| temp_dir().join("pacquet-registry-mock-prepared-registry-info.json"));
        PATH.as_path()
    }

    fn load_from(path: &Path) -> Result<Option<Self>, String> {
        match path.pipe(fs::read_to_string) {
            Ok(text) => text
                .pipe_as_ref(serde_json::from_str::<PreparedRegistryInfo>)
                .map(Some)
                .map_err(|error| {
                    format!("Failed to parse prepared registry info at {}: {error}", path.display())
                }),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => {
                Err(format!("Failed to load prepared registry info at {}: {error}", path.display()))
            }
        }
    }

    #[must_use]
    pub fn try_load() -> Option<Self> {
        [PreparedRegistryInfo::path(), PreparedRegistryInfo::legacy_path()]
            .into_iter()
            .find_map(|path| {
                PreparedRegistryInfo::load_from(path).unwrap_or_else(|error| panic!("{error}"))
            })
    }

    fn save(&self) {
        let text = serde_json::to_string_pretty(self).expect("convert anchor to JSON");
        fs::write(PreparedRegistryInfo::path(), text).expect("write to anchor");
    }

    fn delete(path: &Path) -> Result<(), String> {
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!(
                "Failed to delete prepared registry info at {}: {error}",
                path.display(),
            )),
        }
    }

    pub async fn launch(options: MockInstanceOptions<'_>) -> Self {
        if let Some(prepared) = PreparedRegistryInfo::try_load() {
            eprintln!("warn: Already launched. Skip.");
            return prepared;
        }

        let port = options.port;
        let mock_instance = options.spawn().await;
        let pid = mock_instance.process.id();
        let info = RegistryInfo { port, pid };
        let prepared = PreparedRegistryInfo { info };
        prepared.save();
        #[expect(clippy::mem_forget, reason = "prevent this process from killing itself on drop")]
        forget(mock_instance);
        prepared
    }

    #[must_use]
    pub fn end() -> Option<Self> {
        // Current comes last so the return value matches `try_load`'s
        // preference.
        let (ended, errors) = PreparedRegistryInfo::end_records(&[
            PreparedRegistryInfo::legacy_path(),
            PreparedRegistryInfo::path(),
        ]);
        assert!(errors.is_empty(), "{}", errors.join("\n"));
        ended
    }

    /// Stop the server of every readable record in `paths` and remove that
    /// record. Each record names a different server when several exist. An
    /// unreadable record is kept for investigation. Read and removal errors
    /// are returned after every record has been handled, together with the
    /// last record ended.
    fn end_records(paths: &[&Path]) -> (Option<Self>, Vec<String>) {
        let mut ended = None;
        let mut errors = Vec::new();
        for &path in paths {
            let prepared = match PreparedRegistryInfo::load_from(path) {
                Ok(Some(prepared)) => prepared,
                Ok(None) => continue,
                Err(error) => {
                    errors.push(error);
                    continue;
                }
            };
            let pid = prepared.info.pid;

            eprintln!("info: Terminating pnpr pid {pid}...");
            let killed = kill_process_by_pid(Pid::from_u32(pid), Signal::Interrupt);
            eprintln!("info: kill signal delivered: {killed}");

            if let Err(error) = PreparedRegistryInfo::delete(path) {
                errors.push(error);
            }
            ended = Some(prepared);
        }
        (ended, errors)
    }
}

#[cfg(test)]
mod tests;
