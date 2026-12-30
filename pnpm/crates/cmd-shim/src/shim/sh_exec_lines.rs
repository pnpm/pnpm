/// Whether an already-on-disk POSIX shim has the same `exec` and `export`
/// lines as `expected`, the shim this version writes. The target marker says
/// nothing about the runtime, so it matches a shim whose interpreter,
/// interpreter arguments, or variables have since changed.
#[must_use]
pub fn is_sh_shim_exec_current(existing: &str, expected: &str) -> bool {
    exec_and_export_lines(existing).eq(exec_and_export_lines(expected))
}

fn exec_and_export_lines(shim: &str) -> impl Iterator<Item = &str> {
    shim.lines()
        .map(str::trim_start)
        .filter(|line| line.starts_with("exec ") || line.starts_with("export "))
}
