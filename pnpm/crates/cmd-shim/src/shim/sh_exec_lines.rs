/// Whether an already-on-disk POSIX shim runs the same `exec` lines as
/// `expected`, the shim this version writes. The target marker says nothing
/// about the runtime, so it matches a shim whose interpreter or interpreter
/// arguments have since changed.
#[must_use]
pub fn is_sh_shim_exec_current(existing: &str, expected: &str) -> bool {
    exec_lines(existing).eq(exec_lines(expected))
}

fn exec_lines(shim: &str) -> impl Iterator<Item = &str> {
    shim.lines()
        .map(str::trim_start)
        .filter(|line| line.starts_with("exec "))
}
