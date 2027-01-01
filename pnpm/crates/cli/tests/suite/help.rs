use crate::_utils::{
    assert_failure,
    assert_success,
    pnpm_in,
    write_manifest_value,
};
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use pretty_assertions::assert_eq;
use serde_json::{
    Value,
    json,
};
use std::fs;

fn help_stdout(args: &[&str]) -> String {
    let project = CommandTempCwd::init();
    let output = pnpm_in(&project.workspace)
        .with_args(args)
        .output()
        .expect("run pnpm help");
    assert_success(&output);
    String::from_utf8(output.stdout).expect("help output is UTF-8")
}

#[test]
fn help_all_lists_every_command() {
    let help = help_stdout(&["help"]);
    for command in ["cat-index", "find-hash", "store", "cache"] {
        assert!(help.contains(&format!("\n  {command} ")), "{command} missing from: {help}");
    }
    assert_eq!(help_stdout(&["help", "--all"]), help);
    assert_eq!(help_stdout(&["help", "-a"]), help);
    assert_eq!(help_stdout(&["help", "--all=true"]), help);
    assert_eq!(help_stdout(&["help", "--no-all"]), help);
}

#[test]
fn help_all_with_a_command_prints_that_command() {
    let install_help = help_stdout(&["help", "install"]);
    assert!(install_help.contains("Usage: pnpm install [OPTIONS]"));
    assert_eq!(help_stdout(&["install", "--help"]), install_help);
    assert_eq!(help_stdout(&["help", "-a", "install"]), install_help);
    assert_eq!(help_stdout(&["help", "install", "--all"]), install_help);
}

fn json_help(args: &[&str]) -> Value {
    serde_json::from_str(&help_stdout(args)).expect("one JSON document")
}

fn option<'a>(help: &'a Value, name: &str) -> &'a Value {
    help["options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|option| option["names"][0] == name)
        .unwrap_or_else(|| panic!("missing {name}"))
}

#[test]
fn json_lists_public_commands_and_aliases() {
    let help = json_help(&["help", "--json"]);
    assert_eq!(help["schemaVersion"], 1);
    assert_eq!(help["pnpmVersion"], pnpm_config::PNPM_VERSION);
    assert_eq!(help["path"], json!([]));
    assert_eq!(help["name"], "pnpm");
    assert_eq!(help["aliases"], json!([]));
    assert!(help["description"].is_string());
    assert_eq!(help["positionals"], json!([]));
    let commands = help["subcommands"].as_array().unwrap();
    assert!(commands.contains(&json!({
        "name": "install", "description": "Install packages", "aliases": ["i"]
    })));
    assert!(
        commands
            .iter()
            .all(|command| command["name"] != "completion-server"),
    );
    assert_eq!(json_help(&["--json", "help", "--all"]), help);
    assert_eq!(json_help(&["--all", "help", "--json=true"]), help);
    assert_eq!(json_help(&["help", "--no-json", "--json", "--all=true"]), help);
    assert_eq!(help_stdout(&["help", "--json", "--no-json"]), help_stdout(&["help"]));
    assert_eq!(help_stdout(&["--json", "help", "--no-json"]), help_stdout(&["help"]));
    assert_eq!(help_stdout(&["--no-json", "help", "list"]), help_stdout(&["help", "list"]));
    let own_help = json_help(&["help", "help", "--json"]);
    assert_eq!(option(&own_help, "--json")["maxValues"], 0);
    assert_eq!(option(&own_help, "--all")["names"], json!(["--all", "-a"]));
}

#[test]
fn json_resolves_aliases_and_describes_install_preview_options() {
    let help = json_help(&["help", "install", "--json"]);
    assert_eq!(help, json_help(&["help", "--json", "i"]));
    assert_eq!(help["path"], json!(["install"]));
    assert_eq!(help["aliases"], json!(["i"]));
    assert_eq!(option(&help, "--dry-run")["maxValues"], 0);
    assert_eq!(
        *option(&help, "--json"),
        json!({
            "names": ["--json"],
            "description": "With --dry-run, print dependency and package snapshot changes as JSON",
            "required": false,
            "requiresEquals": false,
            "minValues": 0,
            "maxValues": 0,
            "allowedValues": []
        }),
    );
    assert_eq!(option(&help, "--prod")["names"], json!(["--prod", "--production", "-P"]));
    assert_eq!(option(&help, "--dir")["names"], json!(["--dir", "-C"]));
    assert_eq!(option(&help, "--reporter")["minValues"], 1);
    assert_eq!(option(&help, "--reporter")["maxValues"], 1);
    assert_eq!(
        option(&help, "--reporter")["allowedValues"],
        json!(["default", "append-only", "ndjson", "silent"]),
    );
    assert_eq!(option(&help, "--color")["minValues"], 0);
    assert_eq!(option(&help, "--color")["maxValues"], 1);
    assert_eq!(option(&help, "--color")["requiresEquals"], true);
    for option in help["options"].as_array().unwrap() {
        for name in option["names"].as_array().unwrap() {
            for hidden in
                ["--parallel", "--sequential", "--if-present", "--report-summary", "--no-bail"]
            {
                assert_ne!(name, hidden);
            }
            assert_ne!(name, "--no-color");
            assert_ne!(name, "--no-dry-run");
        }
    }
}

#[test]
fn json_describes_subcommands_and_public_positionals() {
    let store = json_help(&["help", "store", "--json"]);
    assert!(
        store["subcommands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|cmd| cmd["name"] == "add"),
    );
    let nested = json_help(&["help", "store", "add", "--json"]);
    assert_eq!(nested["path"], json!(["store", "add"]));
    assert_eq!(nested["subcommands"], json!([]));
    let packages = &nested["positionals"][0];
    assert_eq!(packages["name"], "PACKAGES");
    assert!(packages["description"].is_string());
    assert_eq!(packages["required"], false);
    assert_eq!(packages["minValues"], 1);
    assert_eq!(packages["maxValues"], Value::Null);
    assert_eq!(packages["allowedValues"], json!([]));

    let run = json_help(&["help", "run-script", "--json"]);
    assert_eq!(option(&run, "--parallel")["maxValues"], 0);
    let add = json_help(&["help", "add", "--json"]);
    assert_eq!(add["positionals"][0]["required"], true);
    assert_eq!(option(&add, "--save-exact")["names"], json!(["--save-exact", "-E", "-e"]));
    let completion = json_help(&["help", "completion", "--json"]);
    assert_eq!(
        completion["positionals"],
        json!([{
            "name": "SHELL", "description": "", "required": false,
            "minValues": 1, "maxValues": 1, "allowedValues": []
        }]),
    );
}

#[test]
fn json_help_rejects_unknown_and_hidden_commands_before_project_dispatch() {
    let project = CommandTempCwd::init();
    let dir = &project.workspace;
    write_manifest_value(
        dir,
        &json!({
            "scripts": { "unknown": r#"node -e "require('fs').writeFileSync('ran','')""# },
        }),
    );
    fs::write(dir.join("pnpm-workspace.yaml"), "invalid: [").unwrap();
    for args in [&["unknown"][..], &["store", "unknown"], &["completion-server"], &["--", "--all"]]
    {
        let output = pnpm_in(dir)
            .with_arg("help")
            .with_args(["--json", "--reporter=ndjson"])
            .with_args(args)
            .output()
            .unwrap();
        assert_failure(&output);
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("unrecognized subcommand"), "{stderr}");
    }
    let output = pnpm_in(dir)
        .with_args(["help", "install", "--json"])
        .output()
        .unwrap();
    assert_success(&output);
    assert!(!dir.join("ran").exists());
    assert!(!dir.join("node_modules").exists());
    assert!(!dir.join("pnpm-lock.yaml").exists());
}

#[test]
fn json_help_is_deterministic_with_redirected_output_and_startup_warnings() {
    let project = CommandTempCwd::init();
    let path = project.workspace.join("help.json");
    let output = pnpm_in(&project.workspace)
        .with_args(["--reporter=ndjson", "help", "install", "--json"])
        .with_env("TRACE", "example=invalid")
        .with_stdout(fs::File::create(&path).unwrap().into())
        .output()
        .unwrap();
    assert_success(&output);
    assert!(String::from_utf8_lossy(&output.stderr).contains("ignoring invalid TRACE filter"));
    assert_eq!(fs::read_to_string(path).unwrap(), help_stdout(&["help", "install", "--json"]));
}

#[test]
fn json_help_keeps_debug_traces_on_stderr() {
    let project = CommandTempCwd::init();
    let expected = help_stdout(&["help", "install", "--json"]);
    for (format, args) in [
        ("pretty", ["pm", "help", "install", "--json"]),
        ("json", ["--json=true", "pm", "help", "install"]),
        ("json", ["--no-json=false", "pm", "help", "install"]),
    ] {
        let output = pnpm_in(&project.workspace)
            .with_args(args)
            .with_env("TRACE", "pnpm_diagnostics=trace")
            .with_env("TRACE_FORMAT", format)
            .output()
            .unwrap();
        assert_success(&output);
        assert!(String::from_utf8_lossy(&output.stderr).contains("enable_tracing_by_env"));
        assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
    }
}

#[test]
fn help_rejects_missing_option_values_before_help_flags() {
    let project = CommandTempCwd::init();
    for args in [
        &["help", "--filter", "--json", "install"][..],
        &["help", "--json", "--filter", "--all", "install"],
        &["--filter", "--no-json", "help", "list"],
        &["--filter", "--json", "help", "list", "--no-json"],
    ] {
        let output = pnpm_in(&project.workspace)
            .with_args(args)
            .output()
            .unwrap();
        assert_failure(&output);
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("a value is required for '--filter"), "{stderr}");
    }
}

#[test]
fn json_help_reads_env_files_on_either_side_of_the_command() {
    let project = CommandTempCwd::init();
    for args in [
        ["--env-file", "missing.env", "help", "--json"],
        ["help", "--json", "--env-file", "missing.env"],
    ] {
        let output = pnpm_in(&project.workspace)
            .with_args(args)
            .output()
            .unwrap();
        assert_failure(&output);
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("ERR_PNPM_ENV_FILE_READ"));
    }
}
