use std::{
    collections::HashMap,
    path::{
        Path,
        PathBuf,
    },
};

#[derive(Clone, Copy)]
pub struct ScriptEnvironment<'a> {
    pub init_cwd: &'a Path,
    /// Path to a `node` binary for `npm_node_execpath` / `NODE`. When
    /// `None`, [`crate::build_env`] falls back to looking `node` up
    /// on `PATH`. Required for native postinstalls that shell out
    /// via `$NODE`.
    pub node_execpath: Option<&'a Path>,
    /// Path written into `npm_execpath` so postinstalls can re-invoke
    /// the package manager. When `None`, `std::env::current_exe()`
    /// is used.
    pub npm_execpath: Option<&'a Path>,
    /// Value written into `npm_config_user_agent`. Caller-supplied
    /// (typically `"pnpm/<version>"`); `None` skips the stamp.
    pub user_agent: Option<&'a str>,
    pub extra_env: &'a HashMap<String, String>,
}

#[derive(Clone, Copy)]
pub struct ScriptExecutionOptions<'a> {
    pub extra_bin_paths: &'a [PathBuf],
    /// Custom shell from `scriptShell` config (e.g. `bash`,
    /// `/usr/local/bin/bash`). `None` means the platform default
    /// that [`crate::select_shell`] picks.
    pub shell: Option<&'a Path>,
    /// The `shellEmulator` config: run the script through pacquet's
    /// built-in shell rather than the platform's.
    pub shell_emulator: bool,
    /// The `.bin` holding the script directory's own executables, when
    /// `modulesDir` puts them somewhere other than
    /// `<dir>/node_modules/.bin`. `None` keeps `<dir>/node_modules/.bin`.
    pub wd_bin_dir: Option<&'a Path>,
}

pub struct ScriptInvocation<'a> {
    pub stage: &'a str,
    pub script: &'a str,
    pub args: &'a [String],
}
