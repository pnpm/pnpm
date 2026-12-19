//! The commands of a tool, and the package an install links them from.
//!
//! An environment's scripts name its interpreter by absolute path, and an
//! install copies or links the files of a package elsewhere. So the package
//! holds a launcher for each command, which runs the script where the
//! environment keeps it.

use super::{
    LockedPypiTool,
    MANIFEST_FILE,
};
use crate::{
    host::Wheel,
    registry::Registry,
};
use miette::{
    IntoDiagnostic,
    Result,
    WrapErr,
    bail,
    miette,
};
use pep508_rs::PackageName;
use pnpm_pypi_tool::BIN_DIR;
use std::{
    collections::BTreeMap,
    fs,
    path::{
        Path,
        PathBuf,
    },
};

/// The sections of `entry_points.txt` whose entries an installer writes
/// scripts for.
const SCRIPT_SECTIONS: [&str; 2] = ["console_scripts", "gui_scripts"];

/// The file extensions Windows runs a script of an environment by.
const WINDOWS_PROGRAM_EXTENSIONS: [&str; 3] = ["exe", "cmd", "bat"];

/// A command of a tool.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Command {
    pub(super) name: String,
    /// The script of the environment that the command runs.
    pub(super) script: PathBuf,
}

/// The commands of the distribution `name` among the wheels `registry`
/// installed into the environment that `tool_dir` links to: its entry
/// points and the scripts its wheel ships. What it requires adds none.
pub(super) fn of_wheel(
    registry: &Registry<'_>,
    name: &PackageName,
    tool_dir: &Path,
) -> Result<Vec<Command>> {
    let wheel = registry.wheels
        .iter()
        .find_map(|((wheel_name, _), wheel)| (wheel_name == name).then_some(wheel))
        .ok_or_else(|| miette!("the environment of Python tool {name} does not hold it"))?;
    let layout = ScriptsLayout::of_host(tool_dir);
    let mut commands = shipped_scripts(wheel, &layout);
    commands.extend(entry_points(wheel, &layout)?);
    commands
        .into_iter()
        .map(|(name, script)| {
            if !is_command_name(&name) {
                bail!(
                    "Python tool {} has a command pnpm cannot link: {name:?}",
                    wheel.metadata.name,
                );
            }
            Ok(Command { name, script })
        })
        .collect()
}

/// The scripts `wheel` ships that are commands, by command name.
fn shipped_scripts(wheel: &Wheel, layout: &ScriptsLayout) -> BTreeMap<String, PathBuf> {
    let dist_info = &wheel.metadata.dist_info;
    let scripts_prefix = format!("{}.data/scripts/", dist_info.trim_end_matches(".dist-info"));
    wheel.files
        .keys()
        .filter_map(|file| file.strip_prefix(&scripts_prefix))
        .filter_map(|file| layout.shipped(file))
        .map(|(command, script)| (command.to_string(), script))
        .collect()
}

/// The scripts an installer writes for the entry points of `wheel`, by
/// command name.
fn entry_points(wheel: &Wheel, layout: &ScriptsLayout) -> Result<BTreeMap<String, PathBuf>> {
    let Some(path) = wheel.files.get(&format!("{}/entry_points.txt", wheel.metadata.dist_info))
    else {
        return Ok(BTreeMap::new());
    };
    let entry_points = fs::read_to_string(path)
        .into_diagnostic()
        .wrap_err_with(|| format!("read {}", path.display()))?;
    Ok(entry_point_names(&entry_points)
        .into_iter()
        .map(|name| (name.to_string(), layout.entry_point(name)))
        .collect())
}

/// The names `entry_points.txt` gives the scripts an installer writes, as
/// Python's `configparser` reads the file: a key ends at the first `=` or
/// `:`, and an indented line continues the value above it.
fn entry_point_names(entry_points: &str) -> Vec<&str> {
    let mut in_script_section = false;
    let mut names = Vec::new();
    for line in entry_points.lines().map(str::trim_end) {
        if let Some(section) = line
            .strip_prefix('[')
            .and_then(|line| line.strip_suffix(']'))
        {
            in_script_section = SCRIPT_SECTIONS.contains(&section);
        } else if in_script_section
            && !line.starts_with(['#', ';', ' ', '\t'])
            && let Some((name, _)) = line.split_once(['=', ':'])
        {
            names.push(name.trim_end());
        }
    }
    names
}

/// Whether `name` is one file name that needs no quoting in a manifest, a
/// shell, or a batch file.
fn is_command_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .chars()
            .all(|character| {
                character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
            })
}

/// Where an environment keeps its scripts, and what it names them.
struct ScriptsLayout {
    scripts_dir: PathBuf,
    windows: bool,
}

impl ScriptsLayout {
    fn of_host(tool_dir: &Path) -> Self {
        let windows = cfg!(windows);
        let scripts_dir = tool_dir
            .join(".venv")
            .join(if windows { "Scripts" } else { "bin" });
        Self { scripts_dir, windows }
    }

    /// The script an installer writes for the entry point `name`.
    fn entry_point(&self, name: &str) -> PathBuf {
        let file = if self.windows { format!("{name}.cmd") } else { name.to_string() };
        self.scripts_dir.join(file)
    }

    /// The command that the script `file` of a wheel is, and where the
    /// environment keeps it. `None` for a file Windows cannot run by name.
    fn shipped<'a>(&self, file: &'a str) -> Option<(&'a str, PathBuf)> {
        if !self.windows {
            return Some((file, self.scripts_dir.join(file)));
        }
        let (command, extension) = file.rsplit_once('.')?;
        WINDOWS_PROGRAM_EXTENSIONS
            .iter()
            .any(|known| known.eq_ignore_ascii_case(extension))
            .then(|| (command, self.scripts_dir.join(file)))
    }
}

/// Write the package of `tool` into `package_dir`: a launcher for each of
/// `commands`, then the manifest that names them. A launcher of a tool is
/// the same bytes whenever it is written, so writing one again changes
/// nothing for an install that reads it meanwhile.
pub(super) fn write_package(
    package_dir: &Path,
    tool: LockedPypiTool<'_>,
    commands: &[Command],
) -> Result<()> {
    if commands.is_empty() {
        bail!(
            "Python distribution {} {} has no commands to install as a tool",
            tool.name,
            tool.version,
        );
    }
    let bin_dir = package_dir.join(BIN_DIR);
    fs::create_dir_all(&bin_dir)
        .into_diagnostic()
        .wrap_err_with(|| format!("create {}", bin_dir.display()))?;
    let mut bin = serde_json::Map::new();
    for command in commands {
        let launcher = Launcher::of_host(command)?;
        let path = bin_dir.join(&launcher.file_name);
        write_executable(&path, launcher.contents.as_bytes())
            .into_diagnostic()
            .wrap_err_with(|| format!("write {}", path.display()))?;
        bin.insert(command.name.clone(), format!("{BIN_DIR}/{}", launcher.file_name).into());
    }
    let manifest = serde_json::json!({
        "name": tool.name,
        "version": tool.version,
        "bin": bin,
    });
    let path = package_dir.join(MANIFEST_FILE);
    pnpm_fs::write_atomic(&path, &serde_json::to_vec_pretty(&manifest).into_diagnostic()?)
        .into_diagnostic()
        .wrap_err_with(|| format!("write {}", path.display()))
}

fn write_executable(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    pnpm_fs::write_atomic(path, contents)?;
    pnpm_fs::file_mode::make_file_executable(&fs::File::open(path)?)
}

/// The file in a package that runs a command.
struct Launcher {
    file_name: String,
    contents: String,
}

impl Launcher {
    fn of_host(command: &Command) -> Result<Self> {
        let script = command.script
            .to_str()
            .ok_or_else(|| {
                let script = command.script.display();
                miette!("{script} is not Unicode")
            })?;
        Ok(if cfg!(windows) {
            Self { file_name: format!("{}.cmd", command.name), contents: batch_launcher(script) }
        } else {
            Self { file_name: command.name.clone(), contents: sh_launcher(script) }
        })
    }
}

fn sh_launcher(script: &str) -> String {
    let script = pnpm_shell_quote::sh_single_quote(script);
    format!("#!/bin/sh\nexec {script} \"$@\"\n")
}

/// A batch file reads `%` as the start of a variable, and no Windows path
/// holds a `"`.
fn batch_launcher(script: &str) -> String {
    let script = script.replace('%', "%%");
    format!("@\"{script}\" %*\r\n")
}

#[cfg(test)]
mod tests;
