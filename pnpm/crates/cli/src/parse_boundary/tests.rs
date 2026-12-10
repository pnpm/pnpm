use super::{
    CommandLineSplit,
    passthrough_from,
};
use crate::config_overrides::names_setting;
use std::ffi::OsString;

fn command_arguments(argv: &[OsString]) -> Vec<OsString> {
    CommandLineSplit::of(argv, names_setting)
        .map_or_else(Vec::new, |split| split.script_arguments())
}

fn pnpm_command_line(argv: &[OsString]) -> Option<Vec<OsString>> {
    CommandLineSplit::of(argv, names_setting).map(|split| split.with_pnpm_arguments_only())
}

fn declared_command_line(argv: &[OsString]) -> Option<Vec<OsString>> {
    CommandLineSplit::of(argv, names_setting).map(|split| split.with_declared_arguments_only())
}

/// `argv` split at the boundary: what pnpm parses, and what it forwards.
fn split(argv: &[&str]) -> (Vec<String>, Vec<String>) {
    let owned: Vec<OsString> = std::iter::once("pnpm")
        .chain(argv.iter().copied())
        .map(OsString::from)
        .collect();
    let boundary = passthrough_from(&owned).unwrap_or(owned.len());
    let to_string = |slot: &OsString| slot.to_string_lossy().into_owned();
    // Skip the `pnpm` slot in the parsed half; it is never interesting.
    (
        owned[1..boundary.max(1)]
            .iter()
            .map(to_string)
            .collect(),
        owned[boundary.min(owned.len())..]
            .iter()
            .map(to_string)
            .collect(),
    )
}

#[test]
fn a_command_taking_a_foreign_command_line_forwards_everything_after_its_first_positional() {
    for (argv, forwarded) in [
        (["run", "show", "--config.foo=bar"].as_slice(), ["--config.foo=bar"].as_slice()),
        (&["run", "show", "--silent"], &["--silent"]),
        (&["run", "show", "-s", "--if-present"], &["-s", "--if-present"]),
        (&["exec", "node", "show.js", "--config.foo=bar"], &["show.js", "--config.foo=bar"]),
        (&["dlx", "cowsay", "--silent"], &["--silent"]),
        (&["create", "vite", "my-app", "--env-file", ".env"], &["my-app", "--env-file", ".env"]),
        (
            &["create", "--allow-build", "esbuild", "vite", "my-app", "--silent"],
            &["my-app", "--silent"],
        ),
        // The recursive and pm prefix forms defer the classification.
        (&["recursive", "run", "show", "--silent"], &["--silent"]),
        (&["m", "run", "show", "--silent"], &["--silent"]),
        (&["pm", "run", "show", "--silent"], &["--silent"]),
        (&["--dir", "/tmp", "pm", "run", "show", "--silent"], &["--silent"]),
        (&["with", "current", "pm", "run", "show", "--silent"], &["--silent"]),
    ] {
        let (_, actual) = split(argv);
        assert_eq!(actual, forwarded, "{argv:?}");
    }
}

#[test]
fn options_before_the_script_name_stay_pnpms() {
    for argv in [
        ["run", "--silent", "show"].as_slice(),
        &["run", "--config.foo=bar", "show"],
        &["-r", "run", "show"],
        &["--dir", "/tmp", "run", "show"],
        &["--filter", "pkg", "exec", "node"],
        &["-C", "/tmp", "run", "show"],
    ] {
        let (_, forwarded) = split(argv);
        assert!(forwarded.is_empty(), "{argv:?} forwards {forwarded:?}");
    }
}

#[test]
fn a_command_parsing_its_own_arguments_owns_all_of_argv() {
    for argv in [
        ["install", "--config.foo=bar"].as_slice(),
        &["add", "foo", "--config.foo=bar"],
        &["list", "--silent"],
        // A package that happens to share an escaping command's name is
        // still just an argument to `add`.
        &["add", "run", "--config.foo=bar"],
    ] {
        let (_, forwarded) = split(argv);
        assert!(forwarded.is_empty(), "{argv:?} forwards {forwarded:?}");
    }
}

#[test]
fn the_fallback_script_forwards_everything_after_its_name() {
    let (_, forwarded) = split(&["some-script", "--config.foo=bar"]);
    assert_eq!(forwarded, ["--config.foo=bar"]);
}

#[test]
fn an_explicit_separator_ends_parsing_wherever_it_appears() {
    for (argv, forwarded) in [
        (["install", "--", "--config.foo=bar"].as_slice(), ["--config.foo=bar"].as_slice()),
        // The script name stays on pnpm's side; the separator and
        // everything after it are the script's.
        (&["run", "show", "--", "--config.foo=bar"], &["--", "--config.foo=bar"]),
        (&["--", "--config.foo=bar"], &["--config.foo=bar"]),
    ] {
        let (_, actual) = split(argv);
        assert_eq!(actual, forwarded, "{argv:?}");
    }
}

/// A command given no positional at all has nothing to forward: bare
/// `pnpm run` lists scripts.
#[test]
fn a_foreign_command_line_without_a_positional_forwards_nothing() {
    for argv in [["run"].as_slice(), &["run", "--silent"], &["exec"]] {
        let (_, forwarded) = split(argv);
        assert!(forwarded.is_empty(), "{argv:?} forwards {forwarded:?}");
    }
}

/// Arity has to come from clap: a value-taking option whose value looks
/// like a positional would otherwise land the boundary on that value and
/// forward pnpm's own later flags to the child.
#[test]
fn a_value_taking_option_does_not_move_the_boundary_onto_its_value() {
    for (argv, forwarded) in [
        // `--package` is `dlx`'s own option, not a global one.
        (
            ["dlx", "--package", "cowsay", "--silent", "cowsay", "--moo", "hi"].as_slice(),
            ["--moo", "hi"].as_slice(),
        ),
        (&["dlx", "--package", "cowsay", "cowsay", "--silent"], &["--silent"]),
        (&["dlx", "--allow-build", "esbuild", "cowsay", "--moo"], &["--moo"]),
        // Value-taking globals, including ones no hand-written list had.
        (&["--workspace-concurrency", "2", "install", "--config.registry=x"], &[]),
        (&["--test-pattern", "**/*.spec.ts", "install", "--config.foo=bar"], &[]),
        (&["--resume-from", "pkg", "-r", "run", "build", "--silent"], &["--silent"]),
    ] {
        let (_, actual) = split(argv);
        assert_eq!(actual, forwarded, "{argv:?}");
    }
}

/// `with` splits on its version, because only some of its invocations hand
/// their arguments to another process.
///
/// `with current` is spliced into pnpm's own argv by `with_current::rewrite`
/// after `env_file` runs, so an option in it is still pnpm's to claim. Any
/// other version execs a child pnpm, so stripping an option would lose it
/// for that child.
#[test]
fn with_forwards_only_for_a_version_that_execs_a_child() {
    // `with current` resumes the scan on the nested command line, so the
    // nested boundary is what applies: ahead of the inner script name the
    // tokens are pnpm's, past it they are the script's.
    let (_, before) = split(&["with", "current", "run", "--config.foo=bar", "build"]);
    assert!(before.is_empty(), "an override ahead of the script name is pnpm's: {before:?}");

    for (argv, forwarded) in [
        (
            ["with", "current", "run", "show", "--config.foo=bar"].as_slice(),
            ["--config.foo=bar"].as_slice(),
        ),
        (&["with", "current", "run", "show", "--silent"], &["--silent"]),
        (&["with", "current", "recursive", "run", "show", "--silent"], &["--silent"]),
        // A nested command that parses its own arguments still owns them.
        (&["with", "current", "install", "--config.foo=bar"], &[]),
    ] {
        let (_, actual) = split(argv);
        assert_eq!(actual, forwarded, "{argv:?}");
    }

    // The whole child command line, command included, forwarding only the
    // options would leave the child pnpm with nothing to run.
    for (argv, forwarded) in [
        (
            ["with", "10", "install", "--config.foo=bar"].as_slice(),
            ["install", "--config.foo=bar"].as_slice(),
        ),
        (&["with", "pnpm@9", "install", "--silent"], &["install", "--silent"]),
    ] {
        let (_, actual) = split(argv);
        assert_eq!(actual, forwarded, "{argv:?}");
    }
}

#[test]
fn command_arguments_are_the_tokens_after_the_command_name() {
    for (argv, arguments) in [
        (["deploy", "--dry-run"].as_slice(), ["--dry-run"].as_slice()),
        (&["deploy", "--dry-run", "out"], &["--dry-run", "out"]),
        (&["--dir", "packages/a", "deploy", "--prod"], &["--prod"]),
        (&["-C", "packages/a", "rebuild", "--pending", "pkg"], &["--pending", "pkg"]),
        (&["pm", "deploy", "--dry-run"], &["--dry-run"]),
        (&["with", "current", "setup", "--force"], &["--force"]),
        (&["recursive", "rebuild", "--pending"], &["--pending"]),
        (&["tasks", "--", "x"], &["--", "x"]),
        (&["clean"], &[]),
        (&[], &[]),
        (&["--", "deploy"], &[]),
        // pnpm's top-level options stay with pnpm.
        (&["deploy", "--filter", "a", "--dry-run", "out"], &["--dry-run", "out"]),
        (&["deploy", "--https-proxy=http://proxy.test", "--dry-run"], &["--dry-run"]),
        (&["deploy", "--https-proxy", "http://proxy.test", "--dry-run"], &["--dry-run"]),
        (&["rebuild", "-r", "--registry=http://registry.test", "pkg"], &["pkg"]),
        (&["deploy", "--store-dir=/store", "--silent", "--no-yes", "out"], &["out"]),
        (&["setup", "-yf"], &["-f"]),
        (&["setup", "-y"], &[]),
        (&["setup", "-fC", "/project"], &["-f"]),
        (&["setup", "-fC/project"], &["-f"]),
        (&["setup", "--no-yes=false", "-f"], &["-f"]),
        (&["tasks", "status", "--https-proxy=http://proxy.test", "group"], &["status", "group"]),
        (&["tasks", "status", "group", "--https-proxy=x"], &["status", "group", "--https-proxy=x"]),
        // Clap reads everything from a trailing var-arg on as the script's.
        (&["tasks", "custom", "--filter", "a"], &["custom", "--filter", "a"]),
        (&["clean", "x", "--registry=y"], &["x", "--registry=y"]),
        (&["deploy", "--", "--filter", "a"], &["--", "--filter", "a"]),
    ] {
        let owned: Vec<OsString> = std::iter::once("pnpm")
            .chain(argv.iter().copied())
            .map(OsString::from)
            .collect();
        let actual: Vec<String> = command_arguments(&owned)
            .iter()
            .map(|argument| argument.to_string_lossy())
            .map(std::borrow::Cow::into_owned)
            .collect();
        assert_eq!(actual, arguments, "{argv:?}");
    }
}

#[test]
fn without_command_arguments_keeps_pnpm_s_options_after_the_command_name() {
    for (argv, expected) in [
        (["deploy", "--custom"].as_slice(), Some(["deploy"].as_slice())),
        (&["deploy", "-C", ".", "--custom"], Some(&["deploy", "-C", "."])),
        (&["--dir", "a", "deploy", "--custom", "out"], Some(&["--dir", "a", "deploy"])),
        (
            &["deploy", "--custom", "--registry=http://registry.test"],
            Some(&["deploy", "--registry=http://registry.test"]),
        ),
        (&["setup", "-fC", "/project"], Some(&["setup", "-C", "/project"])),
        (&["setup", "-yf"], Some(&["setup", "-y"])),
        (&["deploy", "-ZC", "other"], Some(&["deploy", "-ZC", "other"])),
        (&["deploy", "-ZCother"], Some(&["deploy", "-ZCother"])),
        (&["deploy", "-Zx"], Some(&["deploy"])),
        (&["pm", "deploy", "--filter", "a", "--custom"], Some(&["pm", "deploy", "--filter", "a"])),
        (&["tasks", "custom", "--filter", "a"], Some(&["tasks"])),
        (&[], None),
    ] {
        let owned: Vec<OsString> = std::iter::once("pnpm")
            .chain(argv.iter().copied())
            .map(OsString::from)
            .collect();
        let expected: Option<Vec<OsString>> = expected.map(|expected| {
            std::iter::once("pnpm")
                .chain(expected.iter().copied())
                .map(OsString::from)
                .collect()
        });
        assert_eq!(pnpm_command_line(&owned), expected, "argv: {argv:?}");
    }
}

#[test]
fn no_option_of_an_overridable_command_takes_hyphen_values() {
    let grammar = crate::cli_args::grammar();
    let overridable = crate::cli_args::script_override::OVERRIDABLE_COMMANDS
        .iter()
        .map(|name| grammar.find_subcommand(name).expect("overridable command exists"));
    for command in std::iter::once(grammar).chain(overridable) {
        let hyphen_valued: Vec<_> = command
            .get_arguments()
            .filter(|arg| !arg.is_positional())
            .filter(|arg| arg.is_allow_hyphen_values_set())
            .map(clap::Arg::get_id)
            .collect();
        assert!(hyphen_valued.is_empty(), "{}: {hyphen_valued:?}", command.get_name());
    }
}

#[test]
fn split_keeps_pnpm_s_settings_and_option_shaped_values_with_pnpm() {
    for (argv, expected) in [
        (
            ["deploy", "--custom", "--config.trust-policy=bogus"].as_slice(),
            ["deploy", "--config.trust-policy=bogus"].as_slice(),
        ),
        (&["deploy", "--custom", "--trust-policy=bogus"], &["deploy", "--trust-policy=bogus"]),
        (
            &["deploy", "--node-linker", "--https-proxy=http://proxy.test"],
            &["deploy", "--https-proxy=http://proxy.test"],
        ),
    ] {
        let owned: Vec<OsString> = std::iter::once("pnpm")
            .chain(argv.iter().copied())
            .map(OsString::from)
            .collect();
        let expected: Vec<OsString> = std::iter::once("pnpm")
            .chain(expected.iter().copied())
            .map(OsString::from)
            .collect();
        assert_eq!(pnpm_command_line(&owned), Some(expected), "argv: {argv:?}");
    }
    assert_eq!(
        command_arguments(
            &["pnpm", "deploy", "--node-linker", "--https-proxy=http://proxy.test"].map(
                OsString::from
            )
        ),
        ["--node-linker"].map(OsString::from),
    );
}

#[test]
fn the_pre_command_checks_read_what_the_grammar_declares() {
    for (argv, expected) in [
        (
            ["deploy", "--offline", "--custom", "value"].as_slice(),
            ["deploy", "--offline", "value"].as_slice(),
        ),
        (&["deploy", "--custom", "--global"], &["deploy"]),
        (&["deploy", "--node-linker", "--offline"], &["deploy", "--offline"]),
        (&["deploy", "--filter", "a", "--custom"], &["deploy", "--filter", "a"]),
    ] {
        let owned: Vec<OsString> = std::iter::once("pnpm")
            .chain(argv.iter().copied())
            .map(OsString::from)
            .collect();
        let expected: Vec<OsString> = std::iter::once("pnpm")
            .chain(expected.iter().copied())
            .map(OsString::from)
            .collect();
        assert_eq!(declared_command_line(&owned), Some(expected), "argv: {argv:?}");
    }
}

#[cfg(unix)]
#[test]
fn a_value_that_is_not_utf8_does_not_hide_pnpm_s_options() {
    use std::os::unix::ffi::OsStringExt as _;
    let with_bytes = |prefix: &str| {
        let mut bytes = prefix.as_bytes().to_vec();
        bytes.extend([0xff, b'x']);
        OsString::from_vec(bytes)
    };
    let mut invalid_before_c = b"-Z".to_vec();
    invalid_before_c.extend([0xff, b'C', b'x']);
    for token in
        [with_bytes("-ZC"), with_bytes("--trust-policy="), OsString::from_vec(invalid_before_c)]
    {
        let argv = [OsString::from("pnpm"), OsString::from("deploy"), token.clone()];
        assert_eq!(
            pnpm_command_line(&argv),
            Some(vec![OsString::from("pnpm"), OsString::from("deploy"), token.clone()]),
            "{token:?}",
        );
        assert!(command_arguments(&argv).is_empty(), "{token:?}");
    }
}

#[cfg(unix)]
#[test]
fn a_cluster_with_a_value_that_is_not_utf8_is_split_by_owner() {
    use std::os::unix::ffi::OsStringExt as _;
    let with_bytes = |prefix: &str| {
        let mut bytes = prefix.as_bytes().to_vec();
        bytes.extend([0xff, b'x']);
        OsString::from_vec(bytes)
    };
    let argv = [OsString::from("pnpm"), OsString::from("setup"), with_bytes("-fC")];
    assert_eq!(
        pnpm_command_line(&argv),
        Some(vec![OsString::from("pnpm"), OsString::from("setup"), with_bytes("-C")]),
    );
    assert_eq!(command_arguments(&argv), [OsString::from("-f")]);
}

#[cfg(unix)]
#[test]
fn an_option_shaped_value_that_is_not_utf8_stays_an_option() {
    use std::os::unix::ffi::OsStringExt as _;
    let mut proxy = b"--https-proxy=http://proxy.test/".to_vec();
    proxy.push(0xff);
    let proxy = OsString::from_vec(proxy);
    let argv = [
        OsString::from("pnpm"),
        OsString::from("deploy"),
        OsString::from("--node-linker"),
        proxy.clone(),
    ];
    assert_eq!(command_arguments(&argv), [OsString::from("--node-linker")]);
    assert_eq!(
        pnpm_command_line(&argv),
        Some(vec![OsString::from("pnpm"), OsString::from("deploy"), proxy]),
    );
}
