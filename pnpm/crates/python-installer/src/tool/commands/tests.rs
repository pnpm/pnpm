use super::{
    ScriptsLayout,
    batch_launcher,
    entry_point_names,
    is_command_name,
    sh_launcher,
    write_package,
};
use pnpm_pypi_tool::{
    LockedPypiTool,
    PypiResolution,
};
use pretty_assertions::assert_eq;
use std::path::{
    Path,
    PathBuf,
};

#[test]
fn only_script_sections_name_commands() {
    let entry_points = "\
# a comment
[console_scripts]
fake-tool = fake_tool.cli:main
spaced=fake_tool:other [extra]
colon: fake_tool:third
wrapped = fake_tool
  .cli:main = not_a_key
; another comment

[fake_tool.plugins]
plugin = fake_tool.plugins:load

[ console_scripts ]
padded-section = fake_tool:ignored

[gui_scripts]
fake-gui = fake_tool.gui:main
";
    assert_eq!(
        entry_point_names(entry_points),
        ["fake-tool", "spaced", "colon", "wrapped", "fake-gui"],
    );
    assert!(entry_point_names("").is_empty());
}

#[test]
fn a_command_name_is_one_plain_file_name() {
    for name in ["fake-tool", "fake_tool", "fake.tool", "f8"] {
        assert!(is_command_name(name), "{name}");
    }
    for name in ["", ".", "..", ".hidden", "a/b", r"a\b", "a b", "a'b", "a%b", "é"] {
        assert!(!is_command_name(name), "{name}");
    }
}

#[test]
fn a_script_is_where_the_environment_of_its_system_keeps_it() {
    let posix = ScriptsLayout { scripts_dir: PathBuf::from("/tool/.venv/bin"), windows: false };
    assert_eq!(posix.entry_point("fake-tool"), Path::new("/tool/.venv/bin/fake-tool"));
    assert_eq!(
        posix.shipped("fake.sh"),
        Some(("fake.sh", PathBuf::from("/tool/.venv/bin/fake.sh"))),
    );

    let scripts_dir = PathBuf::from("tool").join(".venv").join("Scripts");
    let windows = ScriptsLayout { scripts_dir: scripts_dir.clone(), windows: true };
    assert_eq!(windows.entry_point("fake-tool"), scripts_dir.join("fake-tool.cmd"));
    assert_eq!(windows.shipped("fake.EXE"), Some(("fake", scripts_dir.join("fake.EXE"))));
    assert_eq!(windows.shipped("fake.py"), None);
    assert_eq!(windows.shipped("fake"), None);
}

#[test]
fn a_launcher_runs_the_script_by_its_quoted_path() {
    assert_eq!(
        sh_launcher("/store dir/it's/.venv/bin/fake-tool"),
        "#!/bin/sh\nexec '/store dir/it'\\''s/.venv/bin/fake-tool' \"$@\"\n",
    );
    assert_eq!(
        batch_launcher(r"C:\store dir\100%\.venv\Scripts\fake-tool.cmd"),
        "@\"C:\\store dir\\100%%\\.venv\\Scripts\\fake-tool.cmd\" %*\r\n",
    );
}

fn tool(resolution: &PypiResolution) -> LockedPypiTool<'_> {
    LockedPypiTool { name: "fake-tool", version: "1.0", resolution }
}

fn resolution() -> PypiResolution {
    PypiResolution { python: "3.13".to_string(), environments: Vec::new(), packages: Vec::new() }
}

#[cfg(unix)]
#[test]
fn the_package_names_its_launchers_in_its_manifest() {
    use super::Command;
    use std::{
        fs,
        os::unix::fs::PermissionsExt as _,
    };

    let dir = tempfile::tempdir().unwrap();
    let package_dir = dir.path().join("package");
    let commands = [Command {
        name: "fake-tool".to_string(),
        script: PathBuf::from("/tool/.venv/bin/fake-tool"),
    }];
    let resolution = resolution();

    write_package(&package_dir, tool(&resolution), &commands).unwrap();
    // An install that runs again writes the same package.
    write_package(&package_dir, tool(&resolution), &commands).unwrap();

    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(package_dir.join("package.json")).unwrap()).unwrap();
    assert_eq!(
        manifest,
        serde_json::json!({
            "name": "fake-tool",
            "version": "1.0",
            "bin": { "fake-tool": "bin/fake-tool" },
        }),
    );
    let launcher = package_dir.join("bin/fake-tool");
    assert_eq!(
        fs::read_to_string(&launcher).unwrap(),
        "#!/bin/sh\nexec '/tool/.venv/bin/fake-tool' \"$@\"\n",
    );
    let mode = fs::metadata(&launcher)
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o111, 0o111, "{mode:o}");
}

#[test]
fn a_tool_without_commands_has_no_package() {
    let dir = tempfile::tempdir().unwrap();
    let resolution = resolution();
    let error = write_package(&dir.path().join("package"), tool(&resolution), &[]).unwrap_err();
    assert!(error.to_string().contains("fake-tool 1.0 has no commands"), "{error}");
    assert!(!dir.path().join("package").exists());
}
