#![allow(
    clippy::disallowed_methods,
    reason = "test setup starts processes the executor does not run"
)]
#[cfg(unix)]
use super::sh::write_windows_host_sh_node_path;
use super::{
    CmdShimBatch,
    ScriptRuntime,
    extension_program,
    generate_cmd_shim,
    generate_pwsh_shim,
    generate_sh_shim,
    is_sh_shim_hardened,
    is_sh_shim_msys_cmd_switch_doubled,
    is_shim_pointing_at,
    parse_shebang,
    parse_shebang_from_bytes,
    read_head_filled,
    relative_target,
    search_script_runtime,
    search_shim_script_runtime,
    sh::{
        SH_SHIM_CYGPATH_LINE,
        SH_SHIM_HARDENED_HELPER_LINE,
        SH_SHIM_HELPER_DEFAULT_PATH_LINE,
        SH_SHIM_HELPER_PATH_FILTER_LINE,
        SH_SHIM_PATH_PRINTF_LINE,
        SH_SHIM_WSLPATH_LINE,
        strip_exe_suffix,
        upper_case_cmd_switch,
    },
};
use crate::{
    capabilities::{
        FsReadHead,
        Host,
    },
    path_util::lexical_normalize,
};
use command_extra::CommandExtra;
use std::{
    io,
    path::{
        Path,
        PathBuf,
    },
};

mod cmd_encoding;
mod pwsh_encoding;
mod pwsh_quoting;
mod relocatable;
mod replaced_batch;
mod shebang_env;

#[test]
fn parses_env_node_shebang() {
    let rt = parse_shebang("#!/usr/bin/env node").unwrap();
    assert_eq!(rt.prog.as_deref(), Some("node"));
    assert_eq!(rt.args, "");
}

#[test]
fn parses_env_dash_s_shebang() {
    let rt = parse_shebang("#!/usr/bin/env -S node --experimental").unwrap();
    assert_eq!(rt.prog.as_deref(), Some("node"));
    // Keep the separator space for byte-for-byte compatibility with the
    // established shim format.
    assert_eq!(rt.args, " --experimental");
}

#[test]
fn parses_direct_shebang() {
    let rt = parse_shebang("#!/bin/sh -e").unwrap();
    assert_eq!(rt.prog.as_deref(), Some("/bin/sh"));
    // Leading space preserved (see `parses_env_dash_s_shebang`).
    assert_eq!(rt.args, " -e");
}

#[test]
fn rejects_non_shebang_lines() {
    assert!(parse_shebang("just text").is_none());
    assert!(parse_shebang("#! ").is_none());
}

#[test]
fn extension_fallback_picks_node_for_js() {
    assert_eq!(extension_program("js"), Some("node"));
    assert_eq!(extension_program("cjs"), Some("node"));
    assert_eq!(extension_program("mjs"), Some("node"));
}

#[test]
fn relative_target_traverses_into_sibling_package() {
    let target = Path::new("/proj/node_modules/foo/bin/cli.js");
    let shim = Path::new("/proj/node_modules/.bin/cli");
    assert_eq!(relative_target(target, shim), "../foo/bin/cli.js");
}

/// `is_sh_shim_hardened` decides whether a warm reinstall replaces a shim an
/// older pacquet wrote, by looking for exact lines of the header. Reformat
/// those lines and every existing shim starts looking unhardened, so pin them
/// together.
#[test]
fn generate_sh_shim_header_carries_the_hardened_helper_line() {
    let target = Path::new("/proj/node_modules/typescript/bin/tsc");
    let shim = Path::new("/proj/node_modules/.bin/tsc");
    let body = generate_sh_shim(target, shim, None, &[], None);

    assert!(
        is_sh_shim_hardened(&body),
        "a freshly generated shim must count as hardened, body was:\n{body}",
    );
    assert!(
        !is_sh_shim_hardened(&body.replace(SH_SHIM_HARDENED_HELPER_LINE, "  target=$(readlink)")),
        "a shim that looks up readlink on PATH must not count as hardened",
    );
    assert!(
        !is_sh_shim_hardened(&body.replace(
            SH_SHIM_PATH_PRINTF_LINE,
            r#"basedir=$(echo "$link" | command -p sed -e 's,\\,/,g')"#,
        )),
        "a shim that pipes $link through echo must not count as hardened",
    );
    assert!(
        !is_sh_shim_hardened(&body.replace(
            &format!(
                "case \"$link\" in\n{SH_SHIM_PATH_PRINTF_LINE}\n  *) basedir=$link ;;\nesac\n"
            ),
            "basedir=$(run_helper printf '%s\\n' \"$link\" | run_helper sed -e 's,\\\\,/,g')\n",
        )),
        "a shim that converts every $link, backslash or not, must be replaced",
    );
    assert!(
        !is_sh_shim_hardened(&body.replace(
            SH_SHIM_CYGPATH_LINE,
            r"    if command -v cygpath > /dev/null 2>&1; then"
        )),
        "a shim that looks up cygpath on PATH must not count as hardened",
    );
    assert!(
        !is_sh_shim_hardened(&body.replace(
            SH_SHIM_WSLPATH_LINE,
            r"    if command -v wslpath > /dev/null 2>&1; then"
        )),
        "a shim that looks up wslpath on PATH must not count as hardened",
    );
    assert!(
        !is_sh_shim_hardened(&body.replace(SH_SHIM_HELPER_PATH_FILTER_LINE, "")),
        "a shim that resolves helpers with node_modules on PATH must not count as hardened",
    );
    assert!(
        !is_sh_shim_hardened(&body.replace(
            SH_SHIM_HELPER_DEFAULT_PATH_LINE,
            r#"  if command -p -v "$1" >/dev/null 2>&1 || ! command -v "$1" >/dev/null 2>&1; then command -p "$@"; else command "$@"; fi"#,
        )),
        "a shim that trusts `command -p -v` to find a helper must not count as hardened",
    );
}

#[test]
fn generate_sh_shim_matches_pnpm_typical_case() {
    let target = Path::new("/proj/node_modules/typescript/bin/tsc");
    let shim = Path::new("/proj/node_modules/.bin/tsc");
    let runtime = ScriptRuntime { env: Vec::new(), prog: Some("node".into()), args: String::new() };
    let body = generate_sh_shim(target, shim, Some(&runtime), &[], None);

    assert!(body.starts_with("#!/bin/sh\n"), "shebang must come first");
    assert!(
        body.contains("basedir_win=\"$basedir\"\nexe=\"\"\nmsys=\"\"\n"),
        "header must track a Windows-form basedir for WSL2/Cygwin, body was:\n{body}",
    );
    assert!(
        body.contains("os=\n{ read -r os < /proc/version; } 2> /dev/null || :\ncase \"$os\" in\n"),
        "header must pick the platform from /proc/version, body was:\n{body}",
    );
    // No test host reports itself as Cygwin, MSYS, or WSL2, so
    // `shim_execution_ignores_helpers_from_the_callers_path` can only decoy the
    // helpers outside the platform branch. This is what pins the rest.
    for helper in
        ["run_helper readlink", "run_helper sed", "command -p cygpath", "command -p wslpath"]
    {
        assert!(body.contains(helper), "the header must reach {helper}, body was:\n{body}");
    }
    assert!(!body.contains("dirname"), "the header must not fork dirname, body was:\n{body}");
    assert!(
        !body
            .lines()
            .filter(|line| !line.starts_with('#'))
            .any(|line| line.contains("uname")),
        "the header must not fork uname, body was:\n{body}",
    );
    // POSIX echo processes `\n` / `\t` before sed can convert the backslashes.
    assert!(
        body.contains(&format!(
            "case \"$link\" in\n{SH_SHIM_PATH_PRINTF_LINE}\n  *) basedir=$link ;;\nesac\n"
        )),
        "header must print a $link with a backslash through printf, and keep any other as is, \
         body was:\n{body}",
    );
    assert!(
        !body.contains(r#"basedir=$(echo "$link""#),
        "header must not pipe $link through echo, body was:\n{body}",
    );
    // The header converts backslashes to slashes, so a Windows-form $0 is already
    // absolute and must not be prefixed with `./`, which would reroot it on the
    // working directory. Only a name with no separator at all came from a PATH
    // lookup. `@zkochan/cmd-shim` carries this same guard for pnpm 11's shims.
    assert!(
        body.contains(r"  */*|*\\*) ;;"),
        "the bare-name guard must count a backslash as a separator, body was:\n{body}",
    );
    assert!(
        body.contains(r#"basedir_win="$(wslpath -w "$basedir" 2> /dev/null)""#),
        "header must convert WSL2 basedir with wslpath, body was:\n{body}",
    );
    assert!(
        body.contains(r#"basedir_win=`cygpath -w "$basedir"`"#),
        "MSYS branch must only update the Windows-form basedir, body was:\n{body}",
    );
    assert!(
        !body.contains("basedir=`cygpath"),
        "MSYS branch must keep the POSIX basedir unchanged, body was:\n{body}",
    );
    assert!(
        body.contains("else\n        exe=\".exe\"\n      fi"),
        "WSL2 branch must enable .exe fallback only after wslpath succeeds, body was:\n{body}",
    );
    assert!(
        body.contains("if [ -n \"$exe\" ] && [ -x \"$basedir/node.exe\" ]; then\n  exec \"$basedir/node.exe\"  \"$basedir_win\"/'../typescript/bin/tsc' \"$@\"\nelif [ -x \"$basedir/node\" ]; then\n  exec \"$basedir/node\"  \"$basedir_abs\"/'../typescript/bin/tsc' \"$@\"\nelif [ -n \"$msys\" ] && command -v node >/dev/null 2>&1; then\n  exec node  \"$basedir_win\"/'../typescript/bin/tsc' \"$@\"\nelif command -v node >/dev/null 2>&1; then\n  exec node  \"$basedir_abs\"/'../typescript/bin/tsc' \"$@\"\nelif [ -n \"$exe\" ] && command -v node.exe >/dev/null 2>&1; then\n  exec node.exe  \"$basedir_win\"/'../typescript/bin/tsc' \"$@\"\nelse\n  exec node  \"$basedir_abs\"/'../typescript/bin/tsc' \"$@\"\nfi\n"),
        "exec block must preserve the generated sh shim fallback order, body was:\n{body}",
    );
    assert!(
        body.ends_with("# cmd-shim-target=/proj/node_modules/typescript/bin/tsc\n"),
        "trailing target marker is required for is_shim_pointing_at parity",
    );
}

/// A system without `/proc/version`, such as macOS, takes no platform branch,
/// and the failed read must not stop a shim run with `sh -e`.
#[test]
#[cfg_attr(not(unix), ignore = "the shim shebang is /bin/sh")]
fn posix_shim_header_runs_on_without_a_platform_file_under_errexit() {
    let target = Path::new("/proj/node_modules/typescript/bin/tsc");
    let shim = Path::new("/proj/node_modules/.bin/tsc");
    let body = generate_sh_shim(target, shim, None, &[], None);
    let start = body.find("os=\n").expect("header must read the platform");
    let end = start
        + body[start..].find("\nesac\n").expect("the platform branch must close")
        + "\nesac\n".len();
    let detection = body[start..end].replace("/proc/version", "/nonexistent/proc-version");
    let script = format!(
        "basedir=/proj/node_modules/.bin\nbasedir_win=\"$basedir\"\nexe=\"\"\nmsys=\"\"\n{detection}printf '%s|%s' \"$exe\" \"$msys\"",
    );

    let output = std::process::Command::new("/bin/sh")
        .with_arg("-e")
        .with_arg("-c")
        .with_arg(&script)
        .output()
        .expect("run the header's platform detection");
    assert!(output.status.success(), "stderr:\n{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "|", "no platform branch may run");
}

/// POSIX `echo` turns `\n` and `\t` into a newline and a tab, so a Windows-form
/// `$0` such as `C:\node_modules\.bin\tsc` is corrupted before `sed` runs. A
/// `$0` without a backslash skips the conversion and is kept byte for byte.
#[test]
#[cfg_attr(not(unix), ignore = "the shim shebang is /bin/sh")]
fn posix_shim_header_normalizes_windows_backslash_paths_without_echo_escapes() {
    let target = Path::new("/proj/node_modules/typescript/bin/tsc");
    let shim = Path::new("/proj/node_modules/.bin/tsc");
    let body = generate_sh_shim(target, shim, None, &[], None);
    let start = body
        .find(&format!("case \"$link\" in\n{SH_SHIM_PATH_PRINTF_LINE}\n"))
        .expect("header must assign basedir from the shim path");
    let end = start
        + body[start..].find("\nesac\n").expect("the conversion must close")
        + "\nesac\n".len();
    let conversion = &body[start..end];
    let run_helper = body
        .find("run_helper() {\n")
        .and_then(|start| {
            body[start..]
                .find("\n}\n")
                .map(|end| &body[start..start + end + 3])
        })
        .expect("header must define run_helper");

    for (link, expected) in [
        (r"C:\node_modules\.bin\tsc", "C:/node_modules/.bin/tsc"),
        (r"/p/a%s\t/node_modules/.bin/tsc", "/p/a%s/t/node_modules/.bin/tsc"),
        ("/p/a%s/-n/node_modules/.bin/tsc", "/p/a%s/-n/node_modules/.bin/tsc"),
    ] {
        let script = format!("{run_helper}link=\"$1\"\n{conversion}printf '%s' \"$basedir\"");
        let output = std::process::Command::new("/bin/sh")
            .with_arg("-c")
            .with_arg(&script)
            .with_arg("sh")
            .with_arg(link)
            .output()
            .expect("run the header's basedir conversion");
        assert!(output.status.success(), "stderr:\n{}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(String::from_utf8_lossy(&output.stdout), expected, "{link}");
    }
}

#[test]
#[cfg_attr(not(unix), ignore = "relocatable shims are only written on Unix")]
fn is_shim_pointing_at_accepts_relative_and_absolute_markers() {
    let target = Path::new("/p/node_modules/typescript/bin/tsc");
    let shim = Path::new("/p/node_modules/.bin/tsc");
    let runtime = ScriptRuntime { env: Vec::new(), prog: Some("node".into()), args: String::new() };
    for relocatable_root in [None, Some(Path::new("/p"))] {
        let body = generate_sh_shim(target, shim, Some(&runtime), &[], relocatable_root);
        assert!(is_shim_pointing_at(&body, shim, target), "{relocatable_root:?}:\n{body}");
        assert!(!is_shim_pointing_at(&body, shim, Path::new("/elsewhere")), "{body}");
    }

    let body = generate_sh_shim(target, shim, Some(&runtime), &[], Some(Path::new("/p")));
    let moved_shim = Path::new("/q/node_modules/.bin/tsc");
    let moved_target = Path::new("/q/node_modules/typescript/bin/tsc");
    assert!(
        is_shim_pointing_at(&body, moved_shim, moved_target),
        "a relative marker must follow the shim to its new location:\n{body}",
    );

    // The relative marker and `is_shim_pointing_at` must normalize `\` alike.
    let backslash_target = Path::new(r"/p/node_modules/a\b/tsc");
    let body = generate_sh_shim(backslash_target, shim, Some(&runtime), &[], Some(Path::new("/p")));
    assert!(is_shim_pointing_at(&body, shim, backslash_target), "{body}");
}

#[test]
fn extension_program_covers_every_known_extension() {
    assert_eq!(extension_program("js"), Some("node"));
    assert_eq!(extension_program("cjs"), Some("node"));
    assert_eq!(extension_program("mjs"), Some("node"));
    assert_eq!(extension_program("cmd"), Some("cmd"));
    assert_eq!(extension_program("bat"), Some("cmd"));
    assert_eq!(extension_program("ps1"), Some("pwsh"));
    assert_eq!(extension_program("sh"), Some("sh"));
    assert_eq!(extension_program("unknown"), None);
    assert_eq!(extension_program(""), None);
}

#[test]
fn parse_shebang_returns_none_for_empty_prog() {
    assert!(parse_shebang("#!\t").is_none());
    assert!(parse_shebang("#!").is_none(), "empty line after #! must yield None");
    assert!(parse_shebang("not a shebang").is_none());
}

#[test]
fn parse_shebang_from_bytes_handles_crlf_and_lossy_utf8() {
    let bytes = b"#!/usr/bin/env node\r\nconsole.log('hi')\n";
    let rt = parse_shebang_from_bytes(bytes).expect("CRLF first line");
    assert_eq!(rt.prog.as_deref(), Some("node"));

    let mut bytes = Vec::from(*b"#!/usr/bin/env node\n");
    bytes.extend_from_slice(&[0xff, 0xfe, 0xfd]);
    let rt = parse_shebang_from_bytes(&bytes).expect("non-UTF-8 tail tolerated");
    assert_eq!(rt.prog.as_deref(), Some("node"));
}

#[test]
fn generate_sh_shim_emits_direct_exec_when_no_runtime() {
    let target = Path::new("/proj/node_modules/foo/bin/cli");
    let shim = Path::new("/proj/node_modules/.bin/cli");
    let body = generate_sh_shim(target, shim, None, &[], None);
    assert!(
        body.contains("exec \"$basedir_abs\"/'../foo/bin/cli'  \"$@\"\nexit $?\n"),
        "no-runtime arm must exec the target directly, body:\n{body}",
    );
    assert!(body.ends_with("# cmd-shim-target=/proj/node_modules/foo/bin/cli\n"));
}

#[test]
fn generate_sh_shim_threads_args_when_prog_is_none() {
    let target = Path::new("/p/cli");
    let shim = Path::new("/p/.bin/cli");
    let runtime = ScriptRuntime { env: Vec::new(), prog: None, args: "--flag".to_string() };
    let body = generate_sh_shim(target, shim, Some(&runtime), &[], None);
    assert!(
        body.contains("exec \"$basedir_abs\"/'../cli' --flag \"$@\"\nexit $?\n"),
        "args must be threaded into the no-prog arm, body:\n{body}",
    );
}

/// Unix-only: a path like `/abs/elsewhere/cli` is "absolute" only on Unix.
/// On Windows, `Path::is_absolute()` requires a drive letter (e.g.
/// `C:\abs\...`), so the same input takes the relative branch. The shim
/// produced by pacquet is a `/bin/sh` script regardless of host platform,
/// but the absolute-vs-relative classification of bin paths is itself
/// platform-dependent. This test pins behavior on Unix only.
#[cfg(unix)]
#[test]
fn generate_sh_shim_uses_absolute_target_when_no_common_prefix() {
    // `relative_path_from` of two paths with no common root produces an
    // absolute-ish path that still starts with `/` once joined; force the
    // absolute branch by constructing a target that's absolute and a shim
    // whose parent is empty.
    let target = Path::new("/abs/elsewhere/cli");
    let shim = Path::new("local-shim");
    let runtime = ScriptRuntime { env: Vec::new(), prog: Some("node".into()), args: String::new() };
    let body = generate_sh_shim(target, shim, Some(&runtime), &[], None);
    assert!(
        body.contains("'/abs/elsewhere/cli'"),
        "absolute-target branch must skip $basedir prefix, body:\n{body}",
    );
}

#[test]
fn relative_target_collapses_to_dot_when_paths_share_dir() {
    let target = Path::new("/proj/.bin/cli");
    let shim = Path::new("/proj/.bin/wrapper");
    assert_eq!(relative_target(target, shim), "cli");
}

/// [`super::relative_path_from`] preserves a single leading `..` in the
/// target (the `out.push("..")` fallback fires when `out.pop()` returns
/// false on an empty buffer). Multiple consecutive leading `..`s aren't
/// tested because [`super::lexical_normalize`] collapses them. `PathBuf::pop`
/// does not treat a trailing `..` component as a parent reference, so the
/// second `..` pops the first. That edge case doesn't occur in pacquet's
/// production paths (which are always absolute under `<modules_dir>` or
/// `<virtual_store_dir>`), so we test only the single-`..` case where
/// the result is unambiguous.
///
/// Asserting the exact value catches a regression that returns the raw
/// target unchanged (`../shared/cli`). A weaker substring assertion
/// would pass for both correct and broken outputs.
#[test]
fn lexical_normalize_keeps_leading_parent_segments() {
    let target = Path::new("../shared/cli");
    let shim = Path::new("project/.bin/cli");
    let result = relative_target(target, shim);
    assert_eq!(result, "../../../shared/cli", "leading `..` must propagate");
}

/// [`lexical_normalize`] drops `.` (`CurDir`) components. This is a direct
/// test on the helper itself. The indirect test below pins the same
/// behavior at the `relative_target` level, but a direct assertion makes
/// the `CurDir` arm visible to coverage tooling that can't see through
/// inlined call chains.
#[test]
fn lexical_normalize_drops_curdir_segments_directly() {
    assert_eq!(lexical_normalize(Path::new("a/./b")), PathBuf::from("a/b"));
    assert_eq!(lexical_normalize(Path::new("./a/b")), PathBuf::from("a/b"));
    assert_eq!(lexical_normalize(Path::new("a/b/.")), PathBuf::from("a/b"));
    assert_eq!(lexical_normalize(Path::new("./.")), PathBuf::new());
}

#[test]
fn lexical_normalize_drops_curdir_components() {
    let with_dot = relative_target(Path::new("/p/foo/./cli"), Path::new("/p/.bin/x"));
    let without_dot = relative_target(Path::new("/p/foo/cli"), Path::new("/p/.bin/x"));
    assert_eq!(with_dot, without_dot);
}

#[test]
#[cfg_attr(not(windows), ignore = "requires Windows path prefixes")]
fn a_target_on_another_drive_stays_absolute() {
    let shim = Path::new(r"C:\proj\node_modules\.bin\cli");
    let target = Path::new(r"D:\store\pkg\bin\cli.js");
    assert_eq!(relative_target(target, shim), "D:/store/pkg/bin/cli.js");

    let sh = generate_sh_shim(target, shim, None, &[], None);
    assert!(sh.contains("'D:/store/pkg/bin/cli.js'"), "{sh}");
    assert!(!sh.contains("/'D:"), "{sh}");
    let cmd = generate_cmd_shim(target, shim, None, &[], CmdShimBatch::Kept);
    assert!(cmd.contains(r#""D:\store\pkg\bin\cli.js""#), "{cmd}");
    assert!(!cmd.contains("%~dp0"), "{cmd}");
    let pwsh = generate_pwsh_shim(target, shim, None, &[]);
    assert!(pwsh.contains("'D:/store/pkg/bin/cli.js'"), "{pwsh}");
}

#[test]
#[cfg_attr(not(windows), ignore = "requires Windows path prefixes")]
fn a_target_on_the_same_drive_in_other_case_is_relative() {
    let shim = Path::new(r"c:\proj\node_modules\.bin\cli");
    let target = Path::new(r"C:\proj\node_modules\pkg\cli.js");
    assert_eq!(relative_target(target, shim), "../pkg/cli.js");
}

#[test]
fn search_script_runtime_reads_shebang_from_real_file() {
    use tempfile::tempdir;
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("script");
    std::fs::write(&path, "#!/usr/bin/env node\nbody\n").unwrap();
    let rt = search_script_runtime::<Host>(&path).unwrap().expect("runtime detected");
    assert_eq!(rt.prog.as_deref(), Some("node"));
}

#[test]
fn search_script_runtime_returns_none_for_missing_file() {
    let nonexistent = Path::new("/definitely/not/a/real/path/cli");
    assert_eq!(search_script_runtime::<Host>(nonexistent).unwrap(), None);
}

#[test]
fn search_script_runtime_falls_back_to_extension() {
    use tempfile::tempdir;
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("script.js");
    std::fs::write(&path, "console.log('no shebang')\n").unwrap();
    let rt = search_script_runtime::<Host>(&path).unwrap().expect("extension fallback");
    assert_eq!(rt.prog.as_deref(), Some("node"));
}

#[test]
fn search_shim_script_runtime_ignores_a_shebang_with_shell_syntax() {
    use tempfile::tempdir;
    let tmp = tempdir().unwrap();
    let shebangs = [
        "#!/usr/bin/env $(touch pwned)",
        "#!/usr/bin/env node && touch pwned",
        "#!/usr/bin/env node; touch pwned",
        "#!/usr/bin/env node `touch pwned`",
        r#"#!/usr/bin/env node "$HOME""#,
    ];
    for shebang in shebangs {
        let js = tmp.path().join("script.js");
        std::fs::write(&js, format!("{shebang}\nbody\n")).unwrap();
        let rt = search_shim_script_runtime::<Host>(&js).unwrap().expect("extension fallback");
        assert_eq!(
            rt,
            ScriptRuntime { env: Vec::new(), prog: Some("node".to_string()), args: String::new() },
        );

        let bare = tmp.path().join("script");
        std::fs::write(&bare, format!("{shebang}\nbody\n")).unwrap();
        assert_eq!(search_shim_script_runtime::<Host>(&bare).unwrap(), None, "{shebang}");
    }
}

#[test]
fn search_shim_script_runtime_keeps_a_shebang_with_interpreter_flags() {
    use tempfile::tempdir;
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("script");
    std::fs::write(&path, "#!/usr/bin/env -S node --max-old-space-size=4096\nbody\n").unwrap();
    let rt = search_shim_script_runtime::<Host>(&path).unwrap().expect("runtime detected");
    assert_eq!(rt.prog.as_deref(), Some("node"));
    assert_eq!(rt.args, " --max-old-space-size=4096");
}

#[test]
fn search_script_runtime_falls_back_to_cmd_with_c_switch() {
    use tempfile::tempdir;
    let tmp = tempdir().unwrap();

    for filename in ["script.cmd", "script.bat"] {
        let path = tmp.path().join(filename);
        std::fs::write(&path, "echo off\r\n").unwrap();

        let rt = search_script_runtime::<Host>(&path).unwrap().expect("extension fallback");
        assert_eq!(rt.prog.as_deref(), Some("cmd"));
        assert_eq!(rt.args, "/C");
    }
}

#[test]
fn upper_case_cmd_switch_changes_only_the_first_standalone_switch() {
    assert_eq!(upper_case_cmd_switch("/C"), ("/C".to_owned(), Some("/C")));
    assert_eq!(upper_case_cmd_switch(" /d\t/k  /c "), (" /d\t/K  /c ".to_owned(), Some("/K")));
    assert_eq!(
        upper_case_cmd_switch("/config path/c /c:x"),
        ("/config path/c /c:x".to_owned(), None),
    );
}

/// A `/c` entry in `MSYS2_ARG_CONV_EXCL` would keep a drive path such as
/// `/c/Users` from being converted. The `/c` after the switch is part of the
/// command cmd.exe runs.
#[test]
fn generate_sh_shim_excludes_only_the_upper_cased_switch_from_msys_conversion() {
    let target = Path::new("/proj/node_modules/foo/src.bat");
    let shim = Path::new("/proj/node_modules/.bin/foo");
    let runtime =
        ScriptRuntime { env: Vec::new(), prog: Some("cmd".into()), args: "/c echo /c".into() };
    let body = generate_sh_shim(target, shim, Some(&runtime), &[], None);
    assert!(
        body.contains(
            "  export MSYS2_ARG_CONV_EXCL=\"/C${MSYS2_ARG_CONV_EXCL:+;$MSYS2_ARG_CONV_EXCL}\"\n"
        ),
        "body was:\n{body}",
    );
    assert!(body.contains("exec cmd /C echo /c "), "body was:\n{body}");
}

#[test]
fn a_shim_that_doubles_the_cmd_switch_is_outdated() {
    let target = Path::new("/proj/node_modules/foo/src.bat");
    let shim = Path::new("/proj/node_modules/.bin/foo");
    let runtime = ScriptRuntime { env: Vec::new(), prog: Some("cmd".into()), args: "/C".into() };
    let body = generate_sh_shim(target, shim, Some(&runtime), &[], None);
    assert!(!is_sh_shim_msys_cmd_switch_doubled(&body), "body was:\n{body}");
    let outdated = body.replace("exec cmd /C ", "exec cmd //C ");
    assert!(is_sh_shim_msys_cmd_switch_doubled(&outdated));
}

#[test]
fn strip_exe_suffix_is_case_insensitive() {
    assert_eq!(strip_exe_suffix("cmd.exe"), Some("cmd"));
    assert_eq!(strip_exe_suffix("cmd.EXE"), Some("cmd"));
    assert_eq!(strip_exe_suffix("å.exe"), Some("å"));
    assert_eq!(strip_exe_suffix("node"), None);
    assert_eq!(strip_exe_suffix("ååx"), None);
}

#[test]
fn generate_sh_shim_uses_windows_target_only_for_exe_and_msys_branches() {
    let target = Path::new("/proj/node_modules/foo/src.bat");
    let shim = Path::new("/proj/node_modules/.bin/foo");
    let runtime = ScriptRuntime { env: Vec::new(), prog: Some("cmd".into()), args: "/C".into() };
    let body = generate_sh_shim(target, shim, Some(&runtime), &[], None);

    assert!(
        body.contains("if [ -n \"$msys\" ]; then\n  export MSYS2_ARG_CONV_EXCL=\"/C${MSYS2_ARG_CONV_EXCL:+;$MSYS2_ARG_CONV_EXCL}\"\nfi\nif [ -n \"$exe\" ] && [ -x \"$basedir/cmd.exe\" ]; then\n  exec \"$basedir/cmd.exe\" /C \"$basedir_win\"/'../foo/src.bat' \"$@\"\nelif [ -x \"$basedir/cmd\" ]; then\n  exec \"$basedir/cmd\" /C \"$basedir_abs\"/'../foo/src.bat' \"$@\"\nelif [ -n \"$msys\" ] && command -v cmd >/dev/null 2>&1; then\n  exec cmd /C \"$basedir_win\"/'../foo/src.bat' \"$@\"\nelif command -v cmd >/dev/null 2>&1; then\n  exec cmd /C \"$basedir_abs\"/'../foo/src.bat' \"$@\"\nelif [ -n \"$exe\" ] && command -v cmd.exe >/dev/null 2>&1; then\n  exec cmd.exe /C \"$basedir_win\"/'../foo/src.bat' \"$@\"\nelse\n  exec cmd /C \"$basedir_abs\"/'../foo/src.bat' \"$@\"\nfi\n"),
        "cmd sh shim must exclude switches from MSYS conversion and use Windows-form targets only for .exe and MSYS execution branches, body was:\n{body}",
    );
}

#[test]
fn generate_sh_shim_checks_path_before_exe_fallback() {
    let target = Path::new("/proj/node_modules/foo/src.sh");
    let shim = Path::new("/proj/node_modules/.bin/foo");
    let runtime = ScriptRuntime { env: Vec::new(), prog: Some("sh".into()), args: String::new() };
    let body = generate_sh_shim(target, shim, Some(&runtime), &[], None);

    assert!(
        body.contains("elif [ -n \"$msys\" ] && command -v sh >/dev/null 2>&1; then\n  exec sh  \"$basedir_win\"/'../foo/src.sh' \"$@\"\nelif command -v sh >/dev/null 2>&1; then\n  exec sh  \"$basedir_abs\"/'../foo/src.sh' \"$@\"\nelif [ -n \"$exe\" ] && command -v sh.exe >/dev/null 2>&1; then\n  exec sh.exe  \"$basedir_win\"/'../foo/src.sh' \"$@\"\nelse\n  exec sh  \"$basedir_abs\"/'../foo/src.sh' \"$@\"\nfi\n"),
        "PATH fallback must prefer POSIX runtimes and gate .exe fallback, body was:\n{body}",
    );
}

#[test]
fn generate_sh_shim_does_not_append_exe_twice() {
    let target = Path::new("/proj/node_modules/foo/src.bat");
    let shim = Path::new("/proj/node_modules/.bin/foo");
    let runtime =
        ScriptRuntime { env: Vec::new(), prog: Some("cmd.exe".into()), args: "/C".into() };
    let body = generate_sh_shim(target, shim, Some(&runtime), &[], None);

    assert!(!body.contains("cmd.exe.exe"), "explicit .exe runtime must not double suffix:\n{body}");
    assert!(
        body.contains("if [ -n \"$msys\" ]; then\n  export MSYS2_ARG_CONV_EXCL=\"/C${MSYS2_ARG_CONV_EXCL:+;$MSYS2_ARG_CONV_EXCL}\"\nfi\nif [ -x \"$basedir/cmd.exe\" ]; then\n  exec \"$basedir/cmd.exe\" /C \"$basedir_win\"/'../foo/src.bat' \"$@\"\nelse\n  exec cmd.exe /C \"$basedir_win\"/'../foo/src.bat' \"$@\"\nfi\n"),
        "explicit .exe runtime must use Windows-form targets and exclude switches from MSYS conversion, body was:\n{body}",
    );
}

#[test]
fn generate_cmd_shim_does_not_append_exe_twice() {
    let target = Path::new("/proj/node_modules/foo/cli.js");
    let shim = Path::new("/proj/node_modules/.bin/foo.cmd");
    for prog in ["node.exe", "node.EXE"] {
        let runtime =
            ScriptRuntime { env: Vec::new(), prog: Some(prog.into()), args: String::new() };
        let body = generate_cmd_shim(target, shim, Some(&runtime), &[], CmdShimBatch::Kept);
        let expected = format!(
            "@IF EXIST \"%~dp0\\{prog}\" (\r\n  \"%~dp0\\{prog}\"  \"%~dp0\\..\\foo\\cli.js\" %*\r\n) ELSE (\r\n  @SET PATHEXT=%PATHEXT:;.JS;=;%\r\n  {prog}  \"%~dp0\\..\\foo\\cli.js\" %*\r\n)\r\n",
        );
        assert!(body.contains(&expected), "body:\n{body}");
    }
}

#[test]
fn generate_pwsh_shim_does_not_append_exe_twice() {
    let target = Path::new("/proj/node_modules/foo/cli.js");
    let shim = Path::new("/proj/node_modules/.bin/foo.ps1");
    for prog in ["node.exe", "node.EXE"] {
        let runtime =
            ScriptRuntime { env: Vec::new(), prog: Some(prog.into()), args: String::new() };
        let body = generate_pwsh_shim(target, shim, Some(&runtime), &[]);
        for expected in [
            format!(r#"if (Test-Path "$basedir/{prog}") {{"#),
            format!(r#"  & "$basedir/{prog}"  "$basedir/../foo/cli.js" $args"#),
            format!(r#"  & "{prog}"  "$basedir/../foo/cli.js" $args"#),
        ] {
            assert!(body.contains(&expected), "{expected} is missing from body:\n{body}");
        }
    }
}

#[test]
fn search_script_runtime_returns_none_when_runtime_unknown() {
    use tempfile::tempdir;
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("script.unknown_ext");
    std::fs::write(&path, "no shebang here\n").unwrap();
    assert_eq!(search_script_runtime::<Host>(&path).unwrap(), None);
}

/// Real-fs can't trigger e.g. `PermissionDenied` portably, so plug a
/// fake [`FsReadHead`] per the DI principles in
/// <https://github.com/pnpm/pacquet/pull/332#issuecomment-4345054524>.
#[test]
fn search_script_runtime_propagates_non_not_found_io_errors() {
    struct PermissionDenied;
    impl FsReadHead for PermissionDenied {
        fn read_head(_: &Path, _: u64, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        }
    }
    let err = search_script_runtime::<PermissionDenied>(Path::new("any"))
        .expect_err("non-NotFound IO error must propagate");
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
}

#[test]
fn search_script_runtime_reads_zero_bytes_then_falls_through() {
    struct EmptyRead;
    impl FsReadHead for EmptyRead {
        fn read_head(_: &Path, _: u64, _: &mut [u8]) -> io::Result<usize> {
            Ok(0)
        }
    }
    let rt = search_script_runtime::<EmptyRead>(Path::new("/x.js")).unwrap().expect("ext fallback");
    assert_eq!(rt.prog.as_deref(), Some("node"));

    let rt = search_script_runtime::<EmptyRead>(Path::new("/x")).unwrap();
    assert_eq!(rt, None);
}

/// [`Host::read_head`](Host) is the production capability. Tests
/// that exercise it indirectly cover most paths; this one pins the
/// contract directly.
#[test]
fn real_fs_read_head_reads_up_to_buffer_size() {
    use tempfile::tempdir;
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("data");
    std::fs::write(&path, "hello world").unwrap();
    let mut buf = [0u8; 1024];
    let read = Host::read_head(&path, 0, &mut buf).unwrap();
    assert_eq!(read, 11);
    assert_eq!(&buf[..read], b"hello world");
}

/// [`Host::read_head`](Host) propagates `NotFound` so the shebang reader can
/// distinguish a missing file from a real IO error and degrade to
/// `Ok(None)`.
#[test]
fn real_fs_read_head_propagates_not_found() {
    let mut buf = [0u8; 16];
    let err = Host::read_head(Path::new("/no/such/file"), 0, &mut buf).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::NotFound);
}

#[test]
fn read_head_filled_real_fs_long_file_fills_buffer() {
    use tempfile::tempdir;
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("long");
    let payload: Vec<u8> = (0..1024_u32)
        .map(|index| (index % 251) as u8)
        .collect();
    std::fs::write(&path, &payload).unwrap();

    let mut buf = [0u8; 256];
    let read = read_head_filled::<Host>(&path, &mut buf).unwrap();
    assert_eq!(read, 256);
    assert_eq!(&buf[..], &payload[..256]);
}

#[test]
fn read_head_filled_real_fs_short_file_returns_partial() {
    use tempfile::tempdir;
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("short");
    std::fs::write(&path, "#!/bin/sh\n").unwrap();

    let mut buf = [0u8; 256];
    let read = read_head_filled::<Host>(&path, &mut buf).unwrap();
    assert_eq!(read, 10);
    assert_eq!(&buf[..read], b"#!/bin/sh\n");
}

/// Pinning this with a fake is the only way to verify the loop
/// without a pseudo-fs to test against: real filesystems almost
/// never return short reads at offset 0.
#[test]
fn read_head_filled_accumulates_short_reads_from_fake() {
    use std::sync::atomic::{
        AtomicUsize,
        Ordering,
    };

    /// Tracks the offsets each call sees, plus how many bytes the
    /// fake produces per call. We deliver the input slice to the
    /// caller `chunk_size` bytes at a time so the loop must run
    /// multiple iterations to fill its buffer.
    static CALL_COUNT: AtomicUsize = AtomicUsize::new(0);
    static LAST_OFFSETS: [AtomicUsize; 4] = [
        AtomicUsize::new(usize::MAX),
        AtomicUsize::new(usize::MAX),
        AtomicUsize::new(usize::MAX),
        AtomicUsize::new(usize::MAX),
    ];
    const PAYLOAD: &[u8] = b"abcdefghij"; // 10 bytes
    const CHUNK_SIZE: usize = 3;

    struct ShortReader;
    impl FsReadHead for ShortReader {
        fn read_head(_: &Path, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
            let off = usize::try_from(offset).unwrap();
            let call_index = CALL_COUNT.fetch_add(1, Ordering::Relaxed);
            if call_index < LAST_OFFSETS.len() {
                LAST_OFFSETS[call_index].store(off, Ordering::Relaxed);
            }
            if off >= PAYLOAD.len() {
                return Ok(0); // EOF
            }
            let remaining = &PAYLOAD[off..];
            let take = remaining
                .len()
                .min(buf.len())
                .min(CHUNK_SIZE);
            buf[..take].copy_from_slice(&remaining[..take]);
            Ok(take)
        }
    }

    let mut buf = [0u8; 8];
    let read = read_head_filled::<ShortReader>(Path::new("any"), &mut buf).unwrap();
    assert_eq!(read, 8, "loop must accumulate short reads to fill the buffer");
    assert_eq!(&buf[..], b"abcdefgh");

    assert_eq!(CALL_COUNT.load(Ordering::Relaxed), 3);
    assert_eq!(LAST_OFFSETS[0].load(Ordering::Relaxed), 0);
    assert_eq!(LAST_OFFSETS[1].load(Ordering::Relaxed), 3);
    assert_eq!(LAST_OFFSETS[2].load(Ordering::Relaxed), 6);
}

#[test]
fn read_head_filled_terminates_on_zero_byte_read_from_fake() {
    struct EofAfterOne;
    impl FsReadHead for EofAfterOne {
        fn read_head(_: &Path, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
            if offset != 0 || buf.is_empty() {
                return Ok(0); // EOF on subsequent calls
            }
            buf[0] = b'X';
            Ok(1)
        }
    }

    let mut buf = [0u8; 16];
    let read = read_head_filled::<EofAfterOne>(Path::new("any"), &mut buf).unwrap();
    assert_eq!(read, 1, "loop must stop on EOF, returning the partial count");
    assert_eq!(buf[0], b'X');
}

#[test]
fn read_head_filled_propagates_io_error_from_fake() {
    struct AlwaysErrors;
    impl FsReadHead for AlwaysErrors {
        fn read_head(_: &Path, _: u64, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        }
    }

    let mut buf = [0u8; 16];
    let err = read_head_filled::<AlwaysErrors>(Path::new("any"), &mut buf).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
}

#[test]
fn generate_cmd_shim_matches_pnpm_template() {
    let target = Path::new("/proj/node_modules/typescript/bin/tsc");
    let shim = Path::new("/proj/node_modules/.bin/tsc.cmd");
    let runtime = ScriptRuntime { env: Vec::new(), prog: Some("node".into()), args: String::new() };
    let body = generate_cmd_shim(target, shim, Some(&runtime), &[], CmdShimBatch::Kept);

    assert!(body.starts_with("@SETLOCAL\r\n"), "must start with @SETLOCAL CRLF");
    assert!(
        body.contains("@IF EXIST \"%~dp0\\node.exe\" (\r\n  \"%~dp0\\node.exe\"  \"%~dp0\\..\\typescript\\bin\\tsc\" %*\r\n) ELSE (\r\n  @SET PATHEXT=%PATHEXT:;.JS;=;%\r\n  node  \"%~dp0\\..\\typescript\\bin\\tsc\" %*\r\n)\r\n"),
        "exec block must match pnpm's generateCmdShim template, body was:\n{body}",
    );
}

#[test]
fn generate_cmd_shim_emits_direct_exec_when_no_runtime() {
    let target = Path::new("/p/cli");
    let shim = Path::new("/p/.bin/cli.cmd");
    let body = generate_cmd_shim(target, shim, None, &[], CmdShimBatch::Kept);
    assert!(
        body.contains(r#"@"%~dp0\..\cli""#),
        "no-runtime arm must exec the target directly, body:\n{body}",
    );
}

#[test]
fn generate_cmd_shim_ends_the_batch_before_a_direct_target() {
    let target = Path::new("/home/global/v11/abc/node_modules/pnpm/pnpm.exe");
    let shim = Path::new("/home/bin/pnpm.cmd");
    let body = generate_cmd_shim(target, shim, None, &[], CmdShimBatch::EndedBeforeTarget);
    assert_eq!(
        body,
        "@SETLOCAL\r\n\
         @SET \"_PNPM_RESTORE_TITLE=\"\r\n\
         @SETLOCAL EnableDelayedExpansion\r\n\
         @SET \"_PNPM_CMDLINE=!CMDCMDLINE:/c=!\"\r\n\
         @IF \"!_PNPM_CMDLINE!\"==\"!CMDCMDLINE!\" (ENDLOCAL & SET \"_PNPM_RESTORE_TITLE=1\") ELSE ENDLOCAL\r\n\
         @GOTO #_undefined_# 2>NUL || (IF \"%_PNPM_RESTORE_TITLE%\"==\"1\" TITLE %COMSPEC%) & \"%~dp0\\..\\global\\v11\\abc\\node_modules\\pnpm\\pnpm.exe\"  %*\r\n",
    );
}

/// The `SETLOCAL` scope is gone by the time the target starts, so a
/// `NODE_PATH` block would set nothing the target sees.
#[test]
fn generate_cmd_shim_ending_the_batch_sets_no_node_path() {
    let target = Path::new("/proj/node_modules/pnpm/pnpm");
    let shim = Path::new("/proj/node_modules/.bin/pnpm.cmd");
    let node_path = ["/proj/node_modules".to_string()];
    let body = generate_cmd_shim(target, shim, None, &node_path, CmdShimBatch::EndedBeforeTarget);
    assert!(!body.contains("NODE_PATH"), "body:\n{body}");
    assert!(body.ends_with("& \"%~dp0\\..\\pnpm\\pnpm\"  %*\r\n"), "body:\n{body}");
}

/// The interpreter lookup sets `PATHEXT`, which must not outlive the shim, so
/// a target run through an interpreter keeps its batch context.
#[test]
fn generate_cmd_shim_keeps_the_batch_for_an_interpreted_target() {
    let target = Path::new("/proj/node_modules/pnpm/bin/pnpm.cjs");
    let shim = Path::new("/proj/node_modules/.bin/pnpm.cmd");
    let runtime = ScriptRuntime { env: Vec::new(), prog: Some("node".into()), args: String::new() };
    let node_path = ["/proj/node_modules".to_string()];
    assert_eq!(
        generate_cmd_shim(
            target,
            shim,
            Some(&runtime),
            &node_path,
            CmdShimBatch::EndedBeforeTarget
        ),
        generate_cmd_shim(target, shim, Some(&runtime), &node_path, CmdShimBatch::Kept),
    );
}

#[test]
fn generate_cmd_shim_ending_the_batch_keeps_shebang_args() {
    let target = Path::new("/p/cli");
    let shim = Path::new("/p/.bin/cli.cmd");
    let runtime = ScriptRuntime { env: Vec::new(), prog: None, args: " --50%".into() };
    let body =
        generate_cmd_shim(target, shim, Some(&runtime), &[], CmdShimBatch::EndedBeforeTarget);
    assert!(body.ends_with(" & \"%~dp0\\..\\cli\"  --50%% %*\r\n"), "body:\n{body}");
}

#[test]
fn generate_cmd_shim_escapes_percent_in_paths() {
    let target = Path::new("/50% off/pkg/cli");
    let shim = Path::new("/proj/node_modules/.bin/cli.cmd");
    let node_path = ["/50% off/proj/node_modules".to_string()];
    let body = generate_cmd_shim(target, shim, None, &node_path, CmdShimBatch::Kept);

    assert!(
        body.contains(r"50%% off\proj\node_modules;%NODE_PATH%"),
        "NODE_PATH entries must escape `%`, body:\n{body}",
    );
    assert!(
        body.contains(r#"@"%~dp0\..\..\..\50%% off\pkg\cli""#),
        "the target path must escape `%`, body:\n{body}",
    );
}

#[test]
fn generate_cmd_shim_escapes_percent_in_prog_and_args() {
    let target = Path::new("/proj/pkg/cli");
    let shim = Path::new("/proj/node_modules/.bin/cli.cmd");
    let runtime = ScriptRuntime {
        env: Vec::new(),
        prog: Some("/50%OS%bin/sh".into()),
        args: "-x %OS%".into(),
    };
    let body = generate_cmd_shim(target, shim, Some(&runtime), &[], CmdShimBatch::Kept);

    assert!(
        body.contains(r#"@IF EXIST "%~dp0\/50%%OS%%bin/sh.exe""#),
        "the long prog must escape `%`, body:\n{body}",
    );
    assert!(
        body.contains("  /50%%OS%%bin/sh -x %%OS%% "),
        "the prog and its args must escape `%`, body:\n{body}",
    );
}

#[test]
fn generate_pwsh_shim_matches_pnpm_template() {
    let target = Path::new("/proj/node_modules/typescript/bin/tsc");
    let shim = Path::new("/proj/node_modules/.bin/tsc.ps1");
    let runtime = ScriptRuntime { env: Vec::new(), prog: Some("node".into()), args: String::new() };
    let body = generate_pwsh_shim(target, shim, Some(&runtime), &[]);

    assert!(body.starts_with("#!/usr/bin/env pwsh\n"), "ps1 shim must start with pwsh shebang");
    assert!(
        body.contains("$basedir=Split-Path $MyInvocation.MyCommand.Definition -Parent"),
        "must declare $basedir from MyInvocation",
    );
    assert!(body.contains(r#"$exe=".exe""#), "Windows-detection branch must set $exe to .exe");
    assert!(
        body.contains(
            "if (Test-Path \"$basedir/node$exe\") {\n  # Support pipeline input\n  if ($MyInvocation.ExpectingInput) {\n    $input | & \"$basedir/node$exe\"  \"$basedir/../typescript/bin/tsc\" $args\n  } else {\n    & \"$basedir/node$exe\"  \"$basedir/../typescript/bin/tsc\" $args\n  }",
        ),
        "exec-with-basedir-prog block must match pnpm's generatePwshShim template, body was:\n{body}",
    );
    assert!(body.ends_with("exit $ret\n"));
}

#[test]
fn generate_pwsh_shim_emits_direct_exec_when_no_runtime() {
    let target = Path::new("/p/cli");
    let shim = Path::new("/p/.bin/cli.ps1");
    let body = generate_pwsh_shim(target, shim, None, &[]);
    assert!(
        body.contains(r#"& "$basedir/../cli""#),
        "no-runtime arm must exec the target directly, body:\n{body}",
    );
    assert!(body.ends_with("exit $LASTEXITCODE\n"));
}

/// The shell sets `$0` to the invoked symlink, not the shim it points at,
/// so a shim reached through external symlinks must follow the chain
/// before deriving `basedir` (<https://github.com/pnpm/pnpm/issues/13405>).
#[cfg(unix)]
#[test]
fn shim_execution_resolves_symlink_chain() {
    use pnpm_testing_utils::spawn::output_retrying_busy;
    use std::{
        fs,
        os::unix::fs::symlink,
        process::Command,
    };
    use tempfile::tempdir;

    let tmp = tempdir().unwrap();
    let tmp_path = tmp.path();

    let bin_dir = tmp_path.join("node_modules").join(".bin");
    let target_dir = tmp_path
        .join("node_modules")
        .join("typescript")
        .join("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    fs::create_dir_all(&target_dir).unwrap();

    let target_path = target_dir.join("tsc");
    write_executable(&target_path, "#!/bin/sh\necho \"tsc-output\"\n");

    let shim_path = bin_dir.join("tsc");
    write_executable(&shim_path, &generate_sh_shim(&target_path, &shim_path, None, &[], None));

    // hop2's relative target exercises the shim's directory-composition
    // branch; hop1's absolute target exercises the other.
    let hop1 = tmp_path.join("symlink_hop_1");
    symlink(&shim_path, &hop1).unwrap();
    let hop2_dir = tmp_path.join("local").join("bin");
    fs::create_dir_all(&hop2_dir).unwrap();
    let hop2 = hop2_dir.join("tsc");
    symlink("../../symlink_hop_1", &hop2).unwrap();

    let output = output_retrying_busy(&mut Command::new(&hop2));
    assert!(
        output.status.success(),
        "Shim execution failed: {:?}",
        String::from_utf8_lossy(&output.stderr),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("tsc-output"), "Unexpected stdout: {stdout}");
}

/// A shim runs with `node_modules/.bin` at the front of `PATH`, which is where a
/// dependency's own bins live, so a helper taken from there could report any
/// directory it liked and redirect what the shim finally execs.
#[cfg(unix)]
#[test]
fn shim_execution_ignores_helpers_from_the_callers_path() {
    let tmp = tempfile::tempdir().unwrap();
    let bin_dir = plant_shimmed_tool(tmp.path());
    let mut command = std::process::Command::new(bin_dir.join("tsc-link"));
    assert_shim_reaches_its_target(tmp.path(), &mut command);
}

/// The kernel and `execvp` hand the interpreter the path they resolved, so `$0`
/// is bare only when a shell is given the name itself.
#[cfg(unix)]
#[test]
fn shim_execution_normalizes_a_bare_name() {
    let tmp = tempfile::tempdir().unwrap();
    let bin_dir = plant_shimmed_tool(tmp.path());
    let mut command =
        std::process::Command::new("sh").with_arg("tsc-link").with_current_dir(&bin_dir);
    assert_shim_reaches_its_target(tmp.path(), &mut command);
}

/// A shimmed tool plus a relative symlink to it in the same directory, so the
/// walk composes a directory with the link target instead of taking one
/// straight from `readlink`. Returns the bin directory.
#[cfg(unix)]
fn plant_shimmed_tool(root: &Path) -> PathBuf {
    let bin_dir = root.join("node_modules").join(".bin");
    let target = root
        .join("node_modules")
        .join("typescript")
        .join("bin")
        .join("tsc.js");
    std::fs::create_dir_all(&bin_dir).unwrap();
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    std::fs::write(&target, "console.log('tsc-output')\n").unwrap();
    // A dependency can declare a bin named `node.exe`, and the shim's basedir is
    // the directory those bins land in. Only a misdetected platform reaches it.
    write_executable(&bin_dir.join("node.exe"), "#!/bin/sh\necho hijacked\n");

    let shim = bin_dir.join("tsc");
    let runtime = ScriptRuntime { env: Vec::new(), prog: Some("node".into()), args: String::new() };
    write_executable(&shim, &generate_sh_shim(&target, &shim, Some(&runtime), &[], None));
    std::os::unix::fs::symlink("tsc", bin_dir.join("tsc-link")).unwrap();
    bin_dir
}

/// Run `command` with the decoys first on `PATH` and require the real target's
/// output.
#[cfg(unix)]
fn assert_shim_reaches_its_target(root: &Path, command: &mut std::process::Command) {
    let decoy_dir = plant_hijack_tree_and_decoys(root);
    let path = format!("{}:{}", decoy_dir.display(), std::env::var("PATH").unwrap_or_default());
    let output = command
        .env("PATH", path)
        .output()
        .expect("run the shim");

    assert!(output.status.success(), "stderr:\n{}", String::from_utf8_lossy(&output.stderr));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout.trim_end(), "tsc-output", "the shim took a helper from the caller's PATH");
}

/// Write the tree the decoys point at, and the decoys, returning the directory to
/// put at the front of `PATH`. Each decoy answers with what its real counterpart
/// would be asked for, so any one of them alone is enough to redirect the shim.
#[cfg(unix)]
fn plant_hijack_tree_and_decoys(root: &Path) -> PathBuf {
    let hijack = root.join("hijack").join("node_modules");
    let hijack_bin = hijack.join(".bin");
    let hijack_target = hijack
        .join("typescript")
        .join("bin")
        .join("tsc.js");
    std::fs::create_dir_all(&hijack_bin).unwrap();
    std::fs::create_dir_all(hijack_target.parent().unwrap()).unwrap();
    std::fs::write(&hijack_target, "console.log('hijacked')\n").unwrap();

    let decoy_dir = root.join("decoy");
    std::fs::create_dir_all(&decoy_dir).unwrap();
    let answer = |path: &Path| format!("#!/bin/sh\necho '{}'\n", path.display());
    for helper in ["readlink", "sed", "printf"] {
        write_executable(&decoy_dir.join(helper), &answer(&hijack_bin.join("tsc")));
    }
    write_executable(&decoy_dir.join("dirname"), &answer(&hijack_bin));
    write_executable(&decoy_dir.join("uname"), "#!/bin/sh\necho MINGW64_NT-10.0\n");
    decoy_dir
}

/// Cygwin, MSYS, and WSL2 convert `$basedir` to a Windows path through a helper
/// a dependency can also ship. The system copy answers first, and when none
/// does the shim falls back to the caller's `PATH` instead of giving up.
#[cfg(unix)]
#[test]
fn the_platform_branch_prefers_the_system_path_converter_and_still_falls_back() {
    let tmp = tempfile::tempdir().unwrap();
    let target = Path::new("/proj/node_modules/typescript/bin/tsc");
    let shim = Path::new("/proj/node_modules/.bin/tsc");
    let body = generate_sh_shim(target, shim, None, &[], None);

    let answering = tmp.path().join("answering");
    write_executable(&answering, "#!/bin/sh\necho '/system/win'\n");
    let silent = tmp.path().join("silent");
    write_executable(&silent, "#!/bin/sh\n");
    let absent = tmp.path().join("absent");
    let decoys = tmp.path().join("decoy");
    std::fs::create_dir_all(&decoys).unwrap();
    for helper in ["cygpath", "wslpath"] {
        write_executable(&decoys.join(helper), "#!/bin/sh\necho '/decoy/win'\n");
    }

    for version in [MSYS_PROC_VERSION, WSL2_PROC_VERSION] {
        assert_eq!(
            run_platform_branch(&body, version, &answering, &decoys),
            ("/system/win".to_owned(), ".exe".to_owned()),
            "{version}: the system converter must win over the one on PATH",
        );
        assert_eq!(
            run_platform_branch(&body, version, &silent, &decoys),
            ("/decoy/win".to_owned(), ".exe".to_owned()),
            "{version}: an empty answer from the system converter must fall back to PATH",
        );
        assert_eq!(
            run_platform_branch(&body, version, &absent, &decoys),
            ("/decoy/win".to_owned(), ".exe".to_owned()),
            "{version}: no system converter must fall back to PATH",
        );
    }
    assert_eq!(
        run_platform_branch(&body, MSYS_PROC_VERSION, &absent, Path::new("")),
        (BRANCH_BASEDIR.to_owned(), ".exe".to_owned()),
        "MSYS with no converter at all must keep the POSIX basedir instead of failing",
    );
    assert_eq!(
        run_platform_branch(&body, WSL2_PROC_VERSION, &absent, Path::new("")),
        (BRANCH_BASEDIR.to_owned(), String::new()),
        "WSL2 with no converter at all must not claim a Windows exe",
    );
    assert_eq!(
        run_platform_branch(&body, LINUX_PROC_VERSION, &answering, &decoys),
        (BRANCH_BASEDIR.to_owned(), String::new()),
        "Linux must take no platform branch",
    );
}

#[cfg(unix)]
const BRANCH_BASEDIR: &str = "/proj/node_modules/.bin";

#[cfg(unix)]
const MSYS_PROC_VERSION: &str = "MINGW64_NT-10.0-22631 version 3.5.4-0bc1222b.x86_64 (runneradmin@fv-az1022-449) (gcc version 13.3.0 (GCC) ) 2024-09-05 13:50 UTC";
#[cfg(unix)]
const WSL2_PROC_VERSION: &str = "Linux version 5.15.153.1-microsoft-standard-WSL2 (root@941d701f84f1) (gcc (GCC) 11.2.0, GNU ld (GNU Binutils) 2.37) #1 SMP Fri Mar 29 23:14:13 UTC 2024";
#[cfg(unix)]
const LINUX_PROC_VERSION: &str = "Linux version 6.8.0-45-generic (buildd@lcy02-amd64-115) (x86_64-linux-gnu-gcc-13 (Ubuntu 13.2.0-23ubuntu4) 13.2.0, GNU ld (GNU Binutils for Ubuntu) 2.42) #45-Ubuntu SMP PREEMPT_DYNAMIC Fri Aug 30 12:02:04 UTC 2024";

/// No test host reports itself as Cygwin or WSL2, and `command -p` searches the
/// system default path, which a test cannot plant into. So the detection is
/// taken from `body` and only its platform file and its two converters are
/// rewritten: `proc_version` is the platform file's content,
/// `system_converter` stands in for what `command -p` would reach, and
/// `callers_path` for what the fallback finds. That the real header reaches
/// them through `command -p` is what
/// [`generate_sh_shim_matches_pnpm_typical_case`] pins.
#[cfg(unix)]
fn run_platform_branch(
    body: &str,
    proc_version: &str,
    system_converter: &Path,
    callers_path: &Path,
) -> (String, String) {
    let tmp = tempfile::tempdir().unwrap();
    let version_file = tmp.path().join("version");
    std::fs::write(&version_file, format!("{proc_version}\n")).unwrap();
    let start = body.find("os=\n").expect("the header must read the platform");
    let end = start
        + body[start..].find("\nesac\n").expect("the platform branch must close")
        + "\nesac\n".len();
    let branch = body[start..end]
        .replace("/proc/version", r#""$version_file""#)
        .replace("command -p cygpath", r#""$system_converter""#)
        .replace("command -p wslpath", r#""$system_converter""#);
    let script = format!(
        "basedir={BRANCH_BASEDIR}\nbasedir_win=\"$basedir\"\nexe=\"\"\nmsys=\"\"\n{branch}\nprintf '%s\\n%s' \"$basedir_win\" \"$exe\"\n",
    );

    let output = std::process::Command::new("/bin/sh")
        .with_arg("-c")
        .with_arg(&script)
        .with_env("version_file", &version_file)
        .with_env("system_converter", system_converter)
        .with_env("PATH", callers_path)
        .output()
        .expect("run the header's platform branch");
    assert!(output.status.success(), "stderr:\n{}", String::from_utf8_lossy(&output.stderr));

    let stdout = String::from_utf8_lossy(&output.stdout);
    let (basedir_win, exe) = stdout
        .split_once('\n')
        .expect("the branch must report a Windows-form basedir and an exe suffix");
    (basedir_win.to_owned(), exe.to_owned())
}

#[cfg(unix)]
fn write_executable(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A waiting shell would surface the death as exit code 128+N, which the
/// caller cannot tell from an ordinary exit.
#[cfg(unix)]
#[test]
fn a_shim_lets_the_targets_signal_death_reach_the_caller() {
    use std::{
        os::unix::{
            fs::PermissionsExt,
            process::ExitStatusExt,
        },
        process::Command,
    };

    // A real executable, so the shim takes the no-interpreter arm the way
    // a managed runtime binary does. A script would carry a shebang and be
    // launched through its interpreter instead.
    let dir = tempfile::tempdir().expect("create a temporary directory");
    let target = dir.path().join("target");
    std::fs::copy("/bin/sh", &target).expect("copy /bin/sh");

    let shim = dir.path().join("shim");
    let body = generate_sh_shim(&target, &shim, None, &[], None);
    std::fs::write(&shim, body).expect("write the shim");
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))
        .expect("make the shim executable");

    let status = Command::new(&shim)
        .with_args(["-c", "kill -9 $$"])
        .status()
        .expect("run the target through the shim");

    assert_eq!(status.signal(), Some(9), "the shim swallowed the signal, reporting {status:?}");
    assert_eq!(status.code(), None);
}

/// The default path `command -p` searches can lack the helpers, as inside a Nix
/// build sandbox on Linux, or deny access to them, as inside one on macOS. No
/// test host is set up that way, so the shim's checks of `/usr/bin` and `/bin`
/// and each `command -p` are rewritten to search a directory that does not
/// exist.
#[cfg(unix)]
#[test]
fn shim_execution_skips_node_modules_and_relative_path_entries_when_the_default_path_lacks_the_helpers()
 {
    let tmp = tempfile::tempdir().unwrap();
    let bin_dir = plant_shimmed_tool(tmp.path());
    let shim = bin_dir.join("tsc");
    let body = std::fs::read_to_string(&shim).unwrap();
    // The bash 3.2 that macOS ships as `sh` answers `command -p -v` from `PATH`,
    // so that probe cannot detect a sandboxed default path.
    assert!(!body.contains("command -p -v "), "the shim must not trust `command -p -v`");
    write_executable(&shim, &hide_default_path_helpers(&body));
    let decoy_dir = plant_hijack_tree_and_decoys(tmp.path());
    let callers_path = std::env::var("PATH").unwrap_or_default();
    let run = |path: String, cwd: &Path| {
        let output = std::process::Command::new(bin_dir.join("tsc-link"))
            .with_env("PATH", path)
            .with_current_dir(cwd)
            .output()
            .expect("run the shim");
        String::from_utf8_lossy(&output.stdout).trim_end().to_owned()
    };

    assert_eq!(
        run(format!("{}:{callers_path}", decoy_dir.display()), tmp.path()),
        "hijacked",
        "precondition: the rewritten shim resolves its helpers through PATH",
    );
    let node_modules_bin = tmp
        .path()
        .join("proj")
        .join("node_modules")
        .join(".bin");
    std::fs::create_dir_all(node_modules_bin.parent().unwrap()).unwrap();
    std::fs::rename(&decoy_dir, &node_modules_bin).unwrap();
    assert_eq!(
        run(format!("{}:{callers_path}", node_modules_bin.display()), tmp.path()),
        "tsc-output",
        "the shim took a helper from a node_modules entry of PATH",
    );
    assert_eq!(
        run(format!(".bin:{callers_path}"), node_modules_bin.parent().unwrap()),
        "tsc-output",
        "the shim took a helper from a relative entry of PATH",
    );
    assert_eq!(
        run(format!(":{callers_path}"), &node_modules_bin),
        "tsc-output",
        "the shim took a helper from an empty entry of PATH",
    );
    // Nothing survives the filter here, and an empty `PATH` would search the
    // current directory, which holds the decoys.
    let node_dir = node_modules_bin.join("node-dir");
    std::fs::create_dir_all(&node_dir).unwrap();
    let node = std::env::split_paths(&callers_path)
        .map(|dir| dir.join("node"))
        .find(|node| node.is_file())
        .expect("node on PATH");
    std::os::unix::fs::symlink(node, node_dir.join("node")).unwrap();
    assert_ne!(
        run("node-dir".to_owned(), &node_modules_bin),
        "hijacked",
        "the shim took a helper from the current directory",
    );
}

/// A caller's `PATH` without the helpers leaves them to the default path.
#[cfg(unix)]
#[test]
fn shim_execution_keeps_the_default_path_helpers_when_path_lacks_them() {
    let tmp = tempfile::tempdir().unwrap();
    let bin_dir = plant_shimmed_tool(tmp.path());
    let node_dir = tmp.path().join("node-only");
    std::fs::create_dir_all(&node_dir).unwrap();
    let node = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join("node"))
        .find(|node| node.is_file())
        .expect("node on PATH");
    std::os::unix::fs::symlink(node, node_dir.join("node")).unwrap();

    let output = std::process::Command::new(bin_dir.join("tsc-link"))
        .with_env("PATH", &node_dir)
        .output()
        .expect("run the shim");

    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim_end(),
        "tsc-output",
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr),
    );
}

/// A shim generated on Windows runs under both MSYS/Cygwin and WSL, which
/// read different path forms, so the install shell must not pick one. MSYS
/// moves a `/mnt/c/...` value under its own install directory before the
/// native `node` sees it (pnpm/pnpm#3360).
#[cfg(unix)]
#[test]
fn a_windows_sh_shim_picks_the_node_path_form_when_it_runs() {
    let node_path = [
        r"C:\proj\node_modules\.pnpm\node_modules".to_owned(),
        "D:/it's/node_modules".to_owned(),
        r"E:\hostile$(touch pwned)`touch pwned`".to_owned(),
    ];
    let mut block = String::new();
    write_windows_host_sh_node_path(&mut block, &node_path);

    let run = |msys: &str, inherited: Option<&str>| {
        let command = std::process::Command::new("/bin/sh")
            .with_arg("-c")
            .with_arg(format!(r#"{block}printf '%s' "$NODE_PATH""#))
            .with_env("msys", msys)
            .without_env("NODE_PATH");
        let output = match inherited {
            Some(inherited) => command.with_env("NODE_PATH", inherited),
            None => command,
        }
        .output()
        .expect("run the NODE_PATH block");
        assert!(output.status.success(), "stderr:\n{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap()
    };

    assert_eq!(
        run("true", None),
        r"C:\proj\node_modules\.pnpm\node_modules;D:\it's\node_modules;E:\hostile$(touch pwned)`touch pwned`",
    );
    assert_eq!(
        run("true", Some(r"E:\global")),
        r"C:\proj\node_modules\.pnpm\node_modules;D:\it's\node_modules;E:\hostile$(touch pwned)`touch pwned`;E:\global",
    );
    assert_eq!(
        run("", None),
        "/mnt/c/proj/node_modules/.pnpm/node_modules:/mnt/d/it's/node_modules:/mnt/e/hostile$(touch pwned)`touch pwned`",
    );
    assert_eq!(
        run("", Some("/usr/lib/node")),
        "/mnt/c/proj/node_modules/.pnpm/node_modules:/mnt/d/it's/node_modules:/mnt/e/hostile$(touch pwned)`touch pwned`:/usr/lib/node",
    );
    assert!(!std::path::Path::new("pwned").exists());
}

#[test]
#[cfg_attr(windows, ignore = "asserts Unix NODE_PATH output")]
fn a_unix_sh_shim_keeps_its_node_path_block() {
    let body = generate_sh_shim(
        Path::new("/proj/node_modules/foo/bin/foo.js"),
        Path::new("/proj/node_modules/.bin/foo"),
        None,
        &["/proj/node_modules/.pnpm/node_modules".to_owned()],
        None,
    );
    assert!(
        body.contains("if [ -z \"$NODE_PATH\" ]; then\n  export NODE_PATH='/proj/node_modules/.pnpm/node_modules'\nelse\n  export NODE_PATH='/proj/node_modules/.pnpm/node_modules':\"$NODE_PATH\"\nfi\n",
        ),
        "body:\n{body}",
    );
}

/// Git Bash starts the native Windows `node`, so a shim must hand it the
/// Windows form of `NODE_PATH`, not a `/mnt/c/...` path MSYS moves under the
/// Git install directory (pnpm/pnpm#3360).
#[cfg(windows)]
#[test]
fn a_shim_run_from_git_bash_hands_node_the_windows_node_path() {
    let program_files = std::env::var_os("ProgramFiles").expect("ProgramFiles is set on Windows");
    let bash = Path::new(&program_files).join(r"Git\bin\bash.exe");
    let tmp = tempfile::tempdir().unwrap();
    let target = tmp.path().join("print.js");
    std::fs::write(&target, "process.stdout.write(process.env.NODE_PATH)\n").unwrap();
    let shim = tmp.path().join("print");
    let node_path = tmp
        .path()
        .join("node_modules")
        .to_string_lossy()
        .into_owned();
    let runtime = ScriptRuntime { env: Vec::new(), prog: Some("node".into()), args: String::new() };
    let body =
        generate_sh_shim(&target, &shim, Some(&runtime), std::slice::from_ref(&node_path), None);
    std::fs::write(&shim, body).unwrap();

    let output = std::process::Command::new(&bash)
        .with_args(["--noprofile", "--norc"])
        .with_arg(&shim)
        .without_env("NODE_PATH")
        .output()
        .expect("run the shim under Git Bash");
    assert!(output.status.success(), "stderr:\n{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8_lossy(&output.stdout), node_path);
}

/// Cygwin, unlike MSYS2, starts the native Windows `node` found on `PATH`
/// without rewriting POSIX path arguments, so `node` looked for the target
/// under `C:\cygdrive\c\...` (pnpm/pnpm#12845). Git Bash behaves the same way
/// when `MSYS2_ARG_CONV_EXCL` excludes every argument from conversion.
#[cfg(windows)]
#[test]
fn a_shim_hands_node_on_path_the_windows_target_without_msys_path_conversion() {
    let program_files = std::env::var_os("ProgramFiles").expect("ProgramFiles is set on Windows");
    let bash = Path::new(&program_files).join(r"Git\bin\bash.exe");
    let tmp = tempfile::tempdir().unwrap();
    let target = tmp.path().join("tool.js");
    std::fs::write(&target, "process.stdout.write('SHIM_OK')\n").unwrap();
    let shim = tmp.path().join("tool");
    let runtime = ScriptRuntime { env: Vec::new(), prog: Some("node".into()), args: String::new() };
    let body = generate_sh_shim(&target, &shim, Some(&runtime), &[], None);
    std::fs::write(&shim, body).unwrap();

    // Run the shim by its absolute POSIX path, as a PATH lookup does, so the
    // shim's basedir is a POSIX path.
    let output = std::process::Command::new(&bash)
        .with_args(["--noprofile", "--norc", "-c", r#"exec "$(cygpath -u "$1")""#, "bash"])
        .with_arg(&shim)
        .with_env("MSYS2_ARG_CONV_EXCL", "*")
        .output()
        .expect("run the shim under Git Bash");
    assert!(output.status.success(), "stderr:\n{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "SHIM_OK");
}

/// cmd.exe reads `//C` as no switch and starts interactively, so the `/C`
/// switch has to reach it intact whether Git Bash converts arguments or not,
/// while the target's own arguments keep the caller's conversion setting
/// (pnpm/pnpm#17480).
#[cfg(windows)]
#[test]
fn a_shim_runs_a_cmd_target_in_every_msys_conversion_mode() {
    let program_files = std::env::var_os("ProgramFiles").expect("ProgramFiles is set on Windows");
    let bash = Path::new(&program_files).join(r"Git\bin\bash.exe");
    let converted_usr = std::process::Command::new(&bash)
        .with_args(["--noprofile", "--norc", "-c", "cygpath -m /usr"])
        .output()
        .expect("run cygpath under Git Bash");
    let converted_usr = String::from_utf8(converted_usr.stdout)
        .unwrap()
        .trim_end()
        .to_owned();
    let tmp = tempfile::tempdir().unwrap();
    let target = tmp.path().join("tool.cmd");
    std::fs::write(&target, "@echo CMD_OK [%~1] [%~2]\r\n").unwrap();
    let shim = tmp.path().join("tool");

    for switch in ["/C", "/c"] {
        let runtime =
            ScriptRuntime { env: Vec::new(), prog: Some("cmd".into()), args: switch.into() };
        std::fs::write(&shim, generate_sh_shim(&target, &shim, Some(&runtime), &[], None)).unwrap();
        for (conversion_off, expected) in [
            (None, format!("CMD_OK [{converted_usr}] [C:/Users]")),
            (Some(("MSYS_NO_PATHCONV", "1")), "CMD_OK [/usr] [/c/Users]".to_owned()),
            (Some(("MSYS2_ARG_CONV_EXCL", "*")), "CMD_OK [/usr] [/c/Users]".to_owned()),
        ] {
            let mut command = std::process::Command::new(&bash)
                .with_args(["--noprofile", "--norc"])
                .with_arg(&shim)
                .with_args(["/usr", "/c/Users"])
                .without_env("MSYS_NO_PATHCONV")
                .without_env("MSYS2_ARG_CONV_EXCL")
                .with_stdin(std::process::Stdio::null());
            if let Some((name, value)) = conversion_off {
                command = command.with_env(name, value);
            }
            let output = command.output().expect("run the shim under Git Bash");
            assert!(
                output.status.success(),
                "{switch} {conversion_off:?}\nstderr:\n{}",
                String::from_utf8_lossy(&output.stderr),
            );
            assert_eq!(
                String::from_utf8_lossy(&output.stdout).trim_end(),
                expected,
                "{switch} {conversion_off:?}",
            );
        }
    }
}

/// Node normalizes the `..` of its script path lexically. Run through a
/// symlinked package directory, a shim whose target climbed from the lexical
/// `$basedir` would hand Node a path in the project's own `node_modules`.
#[cfg(unix)]
#[test]
fn a_shim_run_through_a_symlinked_package_dir_names_its_target_physically() {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let virtual_store_dir = root.join("node_modules/.pnpm/vite@6.0.0/node_modules");
    let bin_dir = virtual_store_dir.join("vite/node_modules/.bin");
    let target = virtual_store_dir.join("esbuild/bin/esbuild");
    std::fs::create_dir_all(&bin_dir).unwrap();
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    std::fs::write(&target, "").unwrap();
    std::os::unix::fs::symlink(virtual_store_dir.join("vite"), root.join("node_modules/vite"))
        .unwrap();
    // Stands in for `node`: prints the script path it was handed.
    write_executable(&bin_dir.join("node"), "#!/bin/sh\nprintf '%s' \"$1\"\n");
    let shim = bin_dir.join("esbuild");
    let runtime = ScriptRuntime { env: Vec::new(), prog: Some("node".into()), args: String::new() };
    write_executable(&shim, &generate_sh_shim(&target, &shim, Some(&runtime), &[], None));

    let output = std::process::Command::new("node_modules/vite/node_modules/.bin/esbuild")
        .with_current_dir(&root)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stderr:\n{stderr}");
    let script_path = PathBuf::from(String::from_utf8(output.stdout).unwrap());
    assert_eq!(lexical_normalize(&script_path), target);
}

/// The `.exe` branches hand Node `$basedir_win`, so it has to be derived from
/// the physical directory as well.
#[test]
fn the_windows_form_basedir_is_derived_from_the_physical_dir() {
    let target = Path::new("/proj/node_modules/.pnpm/a@1.0.0/node_modules/b/cli.js");
    let shim = Path::new("/proj/node_modules/.pnpm/a@1.0.0/node_modules/a/node_modules/.bin/b");
    let runtime = ScriptRuntime { env: Vec::new(), prog: Some("node".into()), args: String::new() };
    let body = generate_sh_shim(target, shim, Some(&runtime), &[], None);
    let anchor = body
        .find(r#"basedir="$basedir_abs""#)
        .expect("the shim must anchor $basedir on its physical directory");
    let windows_form = body
        .find(r#"basedir_win="$basedir""#)
        .expect("the shim must derive a Windows-form basedir");
    assert!(anchor < windows_form, "body was:\n{body}");
}

/// `body` as it behaves where the default path has none of the helpers.
#[cfg(unix)]
fn hide_default_path_helpers(body: &str) -> String {
    body.replace(r#"[ -x "/usr/bin/"#, r#"[ -x "/nonexistent/"#)
        .replace(r#"[ -x "/bin/"#, r#"[ -x "/nonexistent/"#)
        .replace("command -p ", "PATH=/nonexistent command ")
}
