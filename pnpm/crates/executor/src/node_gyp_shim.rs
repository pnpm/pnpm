use std::{
    collections::HashMap,
    path::{
        Path,
        PathBuf,
    },
    sync::OnceLock,
};

/// Wrapper directory prepended to a lifecycle script's `PATH`.
const NODE_GYP_BIN_DIR: &str = "node-gyp-bin";

/// The wrapper whose presence proves the payload was shipped. Probed
/// per platform because that is what `PATH` resolution will look for:
/// finding the POSIX script says nothing about whether the `.cmd` twin
/// a Windows script needs was shipped alongside it.
const NODE_GYP_WRAPPER: &str = if cfg!(windows) { "node-gyp.cmd" } else { "node-gyp" };

/// Expose the forwarding shim only when the script environment selects a tool.
pub(crate) fn configured_bin(env: &HashMap<String, String>) -> Option<&'static Path> {
    static RESOLVED: OnceLock<Option<PathBuf>> = OnceLock::new();
    crate::make_env::env_value(env, "npm_config_node_gyp", cfg!(windows))
        .filter(|value| !value.is_empty())?;
    RESOLVED
        .get_or_init(|| {
            let exe = crate::current_executable().ok()?;
            shim_beside(&exe)
        })
        .as_deref()
}

fn shim_beside(exe: &Path) -> Option<PathBuf> {
    // `current_exe` is the path pnpm was launched through on some platforms,
    // macOS among them. The unresolved path is tried first because
    // canonicalizing a path on a Windows network drive yields a verbatim
    // `\\?\UNC` path, which not every program that searches `PATH` accepts.
    shim_in(exe.parent()?)
        .or_else(|| {
            let exe = dunce::canonicalize(exe).ok()?;
            shim_in(exe.parent()?)
        })
}

fn shim_in(exe_dir: &Path) -> Option<PathBuf> {
    let bin_dir = exe_dir.join("dist").join(NODE_GYP_BIN_DIR);
    if bin_dir
        .as_os_str()
        .as_encoded_bytes()
        .contains(&(if cfg!(windows) { b';' } else { b':' }))
    {
        return None;
    }
    bin_dir
        .join(NODE_GYP_WRAPPER)
        .is_file()
        .then_some(bin_dir)
}

#[cfg(test)]
mod tests;
