//! Fish does not tell its children which shell they run in: `FISH_VERSION` is
//! not exported, and `SHELL` names the login shell. The process tree does.

use std::{
    ffi::OsStr,
    iter,
    path::Path,
};
use sysinfo::{
    Pid,
    ProcessRefreshKind,
    ProcessesToUpdate,
    System,
    UpdateKind,
};

/// Programs that `pnpm setup` runs under when an installer or a shim starts
/// it. The shell the user typed the command in is further up.
const LAUNCHERS: [&str; 4] = ["sh", "dash", "node", "pnpm"];

/// Whether `pid` is fish, or a launcher that fish started.
///
/// Any other program ends the search. Past `sudo`, for example, the shell
/// belongs to a user whose config file is not the one to change.
pub(super) fn is_fish_or_launched_from_it(pid: u32) -> bool {
    let Ok(mut system) = System::new() else { return false };
    let mut next = Some(Pid::from_u32(pid));
    iter::from_fn(|| {
        let program = read_program(&mut system, next?)?;
        next = program.parent;
        Some(program)
    })
    .find(|program| !program.is_any_of(&LAUNCHERS))
    .is_some_and(|program| program.is_any_of(&["fish"]))
}

struct Program {
    /// The basenames of `argv[0]` and of the executable. They differ when `sh`
    /// is bash, and when Node.js sets a process title.
    names: [Option<String>; 2],
    parent: Option<Pid>,
}

impl Program {
    fn is_any_of(&self, expected: &[&str]) -> bool {
        self.names
            .iter()
            .flatten()
            .any(|name| expected.contains(&name.as_str()))
    }
}

fn read_program(system: &mut System, pid: Pid) -> Option<Program> {
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        false,
        ProcessRefreshKind::nothing()
            .with_cmd(UpdateKind::Always)
            .with_exe(UpdateKind::Always)
            .without_tasks(),
    );
    let process = system.process(pid)?;
    let argv0 = process.cmd().first().map(Path::new);
    Some(Program {
        names: [argv0, process.exe()].map(|path| path.and_then(program_name)),
        parent: process.parent(),
    })
}

/// A login shell has a `-` in front of its `argv[0]`.
fn program_name(path: &Path) -> Option<String> {
    let name = path.file_name().and_then(OsStr::to_str)?;
    Some(
        name.strip_prefix('-')
            .unwrap_or(name)
            .to_string(),
    )
}

#[cfg(test)]
mod tests;
