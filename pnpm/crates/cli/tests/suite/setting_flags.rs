//! Settings spelled as bare `--<setting>` command-line flags.

use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use pretty_assertions::assert_eq;
use std::{
    fs,
    process::Command,
};

/// Every setting flag, the value it is given, and what `pnpm config get`
/// reports back for it.
const SETTING_FLAGS: [(&[&str], &str, &str); 19] = [
    (&["--cache-dir", "/custom/cache"], "cache-dir", "/custom/cache"),
    (&["--package-import-method", "hardlink"], "package-import-method", "hardlink"),
    (&["--hoist-pattern=eslint"], "hoist-pattern", "[\n  \"eslint\"\n]"),
    (&["--public-hoist-pattern=@types/*"], "public-hoist-pattern", "[\n  \"@types/*\"\n]"),
    (&["--no-hoist"], "hoist", "false"),
    (&["--global-dir=/custom/global"], "global-dir", "/custom/global"),
    (&["--virtual-store-dir=custom_store"], "virtual-store-dir", "custom_store"),
    (&["--modules-dir=custom_modules"], "modules-dir", "custom_modules"),
    (&["--child-concurrency=3"], "child-concurrency", "3"),
    (&["--no-lockfile"], "lockfile", "false"),
    (&["--strict-peer-dependencies"], "strict-peer-dependencies", "true"),
    (&["--side-effects-cache"], "side-effects-cache", "true"),
    (&["--trust-policy", "no-downgrade"], "trust-policy", "no-downgrade"),
    (&["--trust-policy-exclude=lodash"], "trust-policy-exclude", "[\n  \"lodash\"\n]"),
    (&["--trust-policy-ignore-after=5"], "trust-policy-ignore-after", "5"),
    (&["--minimum-release-age", "1440"], "minimum-release-age", "1440"),
    (
        &["--minimum-release-age-exclude", "is-odd", "--minimum-release-age-exclude=is-even"],
        "minimum-release-age-exclude",
        "[\n  \"is-odd\",\n  \"is-even\"\n]",
    ),
    (&["--optimistic-repeat-install"], "optimistic-repeat-install", "true"),
    (&["--shamefully-hoist"], "shamefully-hoist", "true"),
];

#[test]
fn every_setting_flag_reaches_the_config() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages: []\n")
        .expect("write pnpm-workspace.yaml");

    for (flag, setting, expected) in SETTING_FLAGS {
        let output = Command::cargo_bin("pnpm")
            .expect("find the pnpm binary")
            .with_current_dir(&workspace)
            .with_args(flag)
            .with_args(["config", "get", setting])
            .output()
            .expect("run pacquet config get");
        eprintln!("{flag:?} stderr={}", String::from_utf8_lossy(&output.stderr));
        assert!(output.status.success(), "{flag:?} was rejected");
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim_end(), expected, "{flag:?}");
    }

    drop(root);
}

#[test]
fn rejects_undeclared_flags_and_settings() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    for args in [
        &["--prod", "deploy", "out"][..],
        &["-D", "add", "example"],
        &["install", "--no-yes"],
        &["install", "--strict-ssl"],
        &["install", "--config.unknown-setting=true"],
        &["install", "--config.strict-ssl"],
        &["install", "--ignore-scripts=false"],
        &["install", "--ignore-scripts", "false", "--config.ignore-scripts=true", "--help"],
        &[
            "i",
            "--config.link-workspace-packages=false",
            "--link-workspace-packages",
            "deep",
            "--help",
        ],
    ] {
        let output = Command::cargo_bin("pnpm")
            .unwrap()
            .with_current_dir(&workspace)
            .with_args(args)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success()
                && (stderr.contains("unexpected")
                    || stderr.contains("Unknown setting")
                    || stderr.contains("Expected --config.")),
            "{args:?}: {stderr}",
        );
    }
    drop(root);
}
