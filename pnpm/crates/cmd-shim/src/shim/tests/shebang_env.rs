//! Variables a shebang such as `#!/usr/bin/env -S KEY=value node` assigns, in
//! each shim flavor.

use super::{
    super::{
        CmdShimBatch,
        generate_cmd_shim,
        generate_pwsh_shim,
        generate_sh_shim,
        relocatable::is_relocatable_shim,
        search_script_runtime,
        search_shim_script_runtime,
        shebang_env::for_windows_host,
    },
    cmd_encoding::cmd_in_own_console,
};
use crate::capabilities::Host;
use command_extra::CommandExtra;
use pnpm_package_manifest::{
    EnvAssignment,
    ScriptRuntime,
};
use std::{
    fs,
    path::Path,
    process::Command,
};
use tempfile::tempdir;

fn node_with_env(env: &[(&str, &str)]) -> ScriptRuntime {
    ScriptRuntime {
        env: env
            .iter()
            .map(|(name, value)| EnvAssignment {
                name: (*name).to_string(),
                value: (*value).to_string(),
            })
            .collect(),
        prog: Some("node".to_string()),
        args: String::new(),
    }
}

#[test]
fn an_assignment_no_shim_can_embed_falls_back_to_the_extension() {
    let tmp = tempdir().unwrap();
    let script = tmp.path().join("script.js");
    let quoted_or_unsafe = ["A='1'", r"A=1\_2", "A=${HOME}", "A=1`id`", "A=1!B!", "A-B=1"];
    let unexportable = [
        "exe=1",
        "new_node_path=1",
        "UID=1",
        "GROUPS=1",
        "BASH_ALIASES=1",
        "BASH_CMDS=1",
        "BASH_MONOSECONDS=1",
        "BASH_SUBSHELL=a",
        "RANDOM=1",
        "LINENO=1",
        "OPTIND=a",
    ];
    for assignment in quoted_or_unsafe.into_iter().chain(unexportable) {
        let shebang = format!("#!/usr/bin/env -S SAFE=1 {assignment} node --flag");
        fs::write(&script, format!("{shebang}\nbody\n")).unwrap();
        assert_eq!(
            search_shim_script_runtime::<Host>(&script).unwrap(),
            Some(node_with_env(&[])),
            "{shebang}",
        );
    }
}

#[test]
fn an_env_operand_the_parser_cannot_read_is_not_an_interpreter() {
    let tmp = tempdir().unwrap();
    let script = tmp.path().join("script.js");
    for (shebang, prog) in [
        ("#!/usr/bin/env -S SAFE=1 A='1 2' node --flag", "node"),
        ("#!/usr/bin/env -S A=${HOME} node --flag", "node"),
        ("#!/usr/bin/env -S -i A=1 node --flag", "node"),
        ("#!/opt/a=b/node", "/opt/a=b/node"),
    ] {
        fs::write(&script, format!("{shebang}\nbody\n")).unwrap();
        assert_eq!(
            search_script_runtime::<Host>(&script).unwrap(),
            Some(ScriptRuntime { prog: Some(prog.to_string()), ..node_with_env(&[]) }),
            "{shebang}",
        );
    }
}

/// The end of a longer line is not in the bytes read from the file, so its
/// interpreter or last flag may be cut short.
#[test]
fn a_shebang_longer_than_the_bytes_read_falls_back_to_the_extension() {
    let tmp = tempdir().unwrap();
    let script = tmp.path().join("script.js");
    let shebang = |length: usize| {
        let start = "#!/usr/bin/env -S A=";
        let end = " node --flag";
        format!("{start}{}{end}", "x".repeat(length - start.len() - end.len()))
    };
    let args_of = |shebang: &str| {
        fs::write(&script, format!("{shebang}\nbody\n")).unwrap();
        search_shim_script_runtime::<Host>(&script).unwrap().unwrap().args
    };
    assert_eq!(args_of(&shebang(511)), " --flag");
    assert_eq!(args_of(&shebang(512)), "");
    assert_eq!(args_of(&shebang(515)), "");
}

/// `PATH` and `PATHEXT` would hide the interpreter on Windows. The end of a
/// `.cmd` shim reads the others.
#[test]
fn a_windows_host_ignores_the_variables_a_cmd_shim_depends_on() {
    let runtime = node_with_env(&[
        ("FIRST", "1"),
        ("PATH", "/usr/bin"),
        ("Path", "/bin"),
        ("PATHEXT", ".sh"),
        ("ErrorLevel", "0"),
        ("SystemRoot", "/root"),
        ("_pnpm_codepage", "1&ver"),
    ]);
    assert_eq!(for_windows_host(runtime), node_with_env(&[("FIRST", "1")]));
}

#[test]
fn a_windows_host_extends_node_options_in_any_case() {
    let runtime = for_windows_host(node_with_env(&[("node_options", "--no-warnings")]));
    assert!(runtime.env[0].extends_callers_value(), "{runtime:?}");
}

/// The shim's own `node_modules` directories stay in front of a `NODE_PATH`
/// the shebang sets, which replaces the caller's.
#[test]
#[cfg_attr(not(unix), ignore = "the shim shebang is /bin/sh")]
fn sh_shim_extends_the_node_path_of_the_shebang() {
    let tmp = tempdir().unwrap();
    let target = tmp.path().join("cli.js");
    fs::write(&target, "console.log(process.env.NODE_PATH)\n").unwrap();
    let shim = tmp.path().join("shim");
    let runtime = node_with_env(&[("NODE_PATH", "/shebang")]);
    fs::write(&shim, generate_sh_shim(&target, &shim, Some(&runtime), &["/linker".into()], None))
        .unwrap();

    let output = Command::new("/bin/sh")
        .with_arg(&shim)
        .with_env("NODE_PATH", "/caller")
        .output()
        .unwrap();
    eprintln!("{output:?}");
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "/linker:/shebang\n");
}

/// The `NODE_PATH` of a shebang names the same directories wherever the shim is.
#[test]
#[cfg_attr(not(unix), ignore = "relocatable shims are only written on Unix")]
fn the_node_path_of_the_shebang_does_not_tie_a_shim_to_its_place() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let bins = root.join("node_modules/.bin");
    fs::create_dir_all(&bins).unwrap();
    let target = root.join("node_modules/tool/cli.js");
    let runtime = node_with_env(&[("NODE_PATH", "lib")]);
    let is_relocatable = |node_path: &Path| {
        let node_path = [node_path.to_string_lossy().into_owned()];
        let shim =
            generate_sh_shim(&target, &bins.join("tool"), Some(&runtime), &node_path, Some(root));
        eprintln!("SHIM:\n{shim}\n");
        is_relocatable_shim(&shim, &bins, root)
    };
    assert!(is_relocatable(&root.join("node_modules/.pnpm/node_modules")));
    assert!(!is_relocatable(Path::new("/elsewhere/node_modules")));
}

#[test]
fn cmd_shim_sets_the_variables_inside_its_setlocal_scope() {
    let body = generate_cmd_shim(
        Path::new("/proj/pkg/a!b.js"),
        Path::new("/proj/.bin/cli.cmd"),
        Some(&node_with_env(&[("FIRST", "1"), ("SECOND", "?x=(1)&y=50%;")])),
        &["/linker".into()],
        CmdShimBatch::EndedBeforeTarget,
    );
    eprintln!("SHIM:\n{body}\n");
    assert!(body.starts_with(
        "@SETLOCAL\r\n\
         @SETLOCAL DisableDelayedExpansion\r\n\
         @SET \"FIRST=1\"\r\n\
         @SET \"SECOND=?x=(1)&y=50%%;\"\r\n\
         @IF NOT DEFINED NODE_PATH (\r\n",
    ));
}

/// The caller's value may hold quotes around a path with an `&`.
#[test]
fn cmd_shim_extends_the_callers_node_options() {
    let body = generate_cmd_shim(
        Path::new("/proj/pkg/cli.js"),
        Path::new("/proj/.bin/cli.cmd"),
        Some(&node_with_env(&[("NODE_OPTIONS", "--no-warnings")])),
        &[],
        CmdShimBatch::Kept,
    );
    eprintln!("SHIM:\n{body}\n");
    assert!(body.starts_with(
        "@SETLOCAL\r\n\
         @SETLOCAL EnableDelayedExpansion\r\n\
         @IF DEFINED NODE_OPTIONS SET \"NODE_OPTIONS=!NODE_OPTIONS! --no-warnings\"\r\n\
         @IF NOT DEFINED NODE_OPTIONS SET \"NODE_OPTIONS=--no-warnings\"\r\n\
         @SETLOCAL DisableDelayedExpansion\r\n\
         @IF EXIST ",
    ));
}

/// A missing interpreter ends the `try` block, so the `NODE_PATH` restore after
/// the invocation does not run.
#[test]
fn pwsh_shim_restores_the_callers_variables() {
    let generate = |runtime| {
        generate_pwsh_shim(
            Path::new("/proj/pkg/cli.js"),
            Path::new("/proj/.bin/cli.ps1"),
            Some(&runtime),
            &["/linker".into()],
        )
    };
    let body = generate(node_with_env(&[("FIRST", "1"), ("NODE_OPTIONS", "--x=y")]));
    eprintln!("SHIM:\n{body}\n");

    let without_env = generate(node_with_env(&[]));
    let basedir_line = "$basedir=Split-Path $MyInvocation.MyCommand.Definition -Parent\n";
    let (first_lines, commands) = without_env.split_once(basedir_line).unwrap();
    assert_eq!(
        body,
        format!(
            "{first_lines}{basedir_line}\
             $caller_env=@($env:FIRST, $env:NODE_OPTIONS)\n\
             try {{\n\
             $env:FIRST='1'\n\
             $env:NODE_OPTIONS=\"$env:NODE_OPTIONS --x=y\".Trim()\n\
             {commands}\
             }} finally {{\n\
             $env:NODE_PATH=$env_node_path\n\
             $env:FIRST=$caller_env[0]\n\
             $env:NODE_OPTIONS=$caller_env[1]\n\
             }}\n",
        ),
    );
}

const PRINT_ENV_AND_EXIT: &str = "const { SHIM_FIRST, SHIM_SECOND, NODE_PATH, NODE_OPTIONS } = process.env\nconsole.log([SHIM_FIRST, SHIM_SECOND, NODE_PATH, NODE_OPTIONS].join())\nprocess.exit(7)\n";

fn windows_shim_runtime() -> ScriptRuntime {
    node_with_env(&[
        ("SHIM_FIRST", "1"),
        ("SHIM_SECOND", "a:*,@b/?c=(d)&e=50%;"),
        ("NODE_PATH", "shebang"),
        ("NODE_OPTIONS", "--no-warnings"),
    ])
}

/// Run `driver`, a script that sets `SHIM_FIRST` and `NODE_PATH`, runs the shim
/// beside it, and prints the exit code and the variables it has afterwards. It
/// inherits a `NODE_OPTIONS` like the one pnpm passes, with a quoted path.
fn assert_shim_leaves_the_callers_variables(driver: Command) {
    let output = driver
        .without_env("SHIM_SECOND")
        .with_env("NODE_OPTIONS", r#"--title="R&D ^(a)!""#)
        .output()
        .unwrap();
    eprintln!("{output:?}");
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).lines().collect::<Vec<_>>(),
        [
            r#"1,a:*,@b/?c=(d)&e=50%;,\linker;shebang,--title="R&D ^(a)!" --no-warnings"#,
            "7,caller,,caller-path",
            r#"NODE_OPTIONS=--title="R&D ^(a)!""#,
        ],
    );
}

#[test]
#[cfg_attr(not(windows), ignore = "requires Windows cmd.exe")]
fn cmd_shim_runs_with_the_variables_and_leaves_the_callers() {
    let root = tempdir().unwrap();
    let target = root.path().join("cli.js");
    fs::write(&target, PRINT_ENV_AND_EXIT).unwrap();
    let shim = root.path().join("shim.cmd");
    let runtime = windows_shim_runtime();
    let node_path = ["/linker".to_string()];
    let body = generate_cmd_shim(&target, &shim, Some(&runtime), &node_path, CmdShimBatch::Kept);
    fs::write(&shim, body).unwrap();
    fs::write(
        root.path().join("run.cmd"),
        "@echo off\r\n\
         set \"SHIM_FIRST=caller\"\r\n\
         set \"NODE_PATH=caller-path\"\r\n\
         call shim.cmd\r\n\
         echo %ERRORLEVEL%,%SHIM_FIRST%,%SHIM_SECOND%,%NODE_PATH%\r\n\
         set NODE_OPTIONS\r\n\
         exit /b 0\r\n",
    )
    .unwrap();

    assert_shim_leaves_the_callers_variables(
        Command::new("cmd.exe")
            .with_args(["/d", "/c", "run.cmd"])
            .with_current_dir(root.path()),
    );
}

/// The non-ASCII target makes the shim restore the code page after it ran.
#[test]
#[cfg_attr(not(windows), ignore = "requires Windows cmd.exe")]
fn the_shebang_cannot_change_how_a_cmd_shim_ends() {
    let root = tempdir().unwrap();
    let target = root.path().join("é.js");
    let shebang = "#!/usr/bin/env -S ERRORLEVEL=0 _PNPM_CODEPAGE=1&md,injected node_options=--no-warnings node";
    fs::write(
        &target,
        format!("{shebang}\nconsole.log(process.env.NODE_OPTIONS)\nprocess.exit(7)\n"),
    )
    .unwrap();
    let runtime = search_shim_script_runtime::<Host>(&target).unwrap();
    let shim = root.path().join("shim.cmd");
    fs::write(&shim, generate_cmd_shim(&target, &shim, runtime.as_ref(), &[], CmdShimBatch::Kept))
        .unwrap();
    fs::write(root.path().join("run.cmd"), "@call shim.cmd\r\n@exit %ERRORLEVEL%\r\n").unwrap();

    let output = cmd_in_own_console()
        .with_args(["/d", "/c", "run.cmd"])
        .with_current_dir(root.path())
        .with_env("NODE_OPTIONS", "--no-deprecation")
        .output()
        .unwrap();
    eprintln!("{output:?}");
    assert_eq!(output.status.code(), Some(7));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout.trim_end(), "--no-deprecation --no-warnings");
    assert!(!root.path().join("injected").exists());
}

#[test]
#[cfg_attr(not(windows), ignore = "requires Windows PowerShell 5.1")]
fn pwsh_shim_runs_with_the_variables_and_restores_the_callers() {
    let root = tempdir().unwrap();
    let target = root.path().join("cli.js");
    fs::write(&target, PRINT_ENV_AND_EXIT).unwrap();
    let shim = root.path().join("shim.ps1");
    let runtime = windows_shim_runtime();
    fs::write(&shim, generate_pwsh_shim(&target, &shim, Some(&runtime), &["/linker".into()]))
        .unwrap();
    let driver = root.path().join("run.ps1");
    fs::write(
        &driver,
        "$env:SHIM_FIRST='caller'\n\
         $env:NODE_PATH='caller-path'\n\
         & \"$PSScriptRoot/shim.ps1\"\n\
         if (Test-Path env:SHIM_SECOND) { 'SHIM_SECOND leaked' }\n\
         \"$LASTEXITCODE,$env:SHIM_FIRST,$env:SHIM_SECOND,$env:NODE_PATH\"\n\
         \"NODE_OPTIONS=$env:NODE_OPTIONS\"\n\
         exit 0\n",
    )
    .unwrap();

    assert_shim_leaves_the_callers_variables(
        Command::new("powershell.exe")
            .with_args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
            .with_arg(&driver),
    );
}
