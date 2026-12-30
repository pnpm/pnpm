use crate::process::Command;
#[cfg(windows)]
use crate::{
    script_args::{
        ArgQuoting,
        build_command,
        quote_program_for_cmd,
    },
    shell::{
        is_windows_batch_file,
        select_shell,
    },
};
use std::path::Path;

/// The command that runs `program` with `args`.
///
/// On Windows, [`Command`] refuses a batch file whose path contains `%` or
/// `^`, so such a file, and only such a file, runs through an explicit
/// `cmd`.
#[must_use]
pub fn program_command(program: &Path, args: &[String]) -> Command {
    #[cfg(windows)]
    if let Some(command) = escaped_batch_command(program, args) {
        return command;
    }
    let mut command = Command::new(program);
    command.args(args);
    command
}

#[cfg(windows)]
fn escaped_batch_command(program: &Path, args: &[String]) -> Option<Command> {
    let path = program.to_str()?;
    if !is_windows_batch_file(program) || !path.contains(['%', '^']) {
        return None;
    }
    let shell = select_shell(None, cfg!(windows)).ok()?;
    let line =
        build_command(&quote_program_for_cmd(path), args, ArgQuoting::Cmd { double_escape: true });
    let mut command = Command::new(shell.program);
    // The modes `Command` itself runs a batch file in, whatever the registry
    // sets as the default.
    command
        .args(["/e:on", "/v:off"])
        .args(shell.args);
    // `/s` strips this outer pair of quotes and keeps the rest of the line.
    command.raw_arg(format!(r#""{line}""#));
    Some(command)
}
