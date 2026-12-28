use crate::_utils::pnpm_in;
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use std::{
    fs,
    path::Path,
};

fn project(workspace: &Path) {
    fs::write(workspace.join("package.json"), r#"{"dependencies":{"@pnpm.e2e/foo":"^100.0.0"}}"#)
        .unwrap();
    fs::write(workspace.join(".pnpmfile.mjs"), "export { scanner } from './scanner.mjs'").unwrap();
    fs::write(
        workspace.join("scanner.mjs"),
        r"
export const scanner = {
  version: '1',
  async scan({ packages }) {
    const [pkg] = packages
    if (pkg.name !== '@pnpm.e2e/foo' || pkg.requestedRange !== '^100.0.0' ||
        pkg.version !== '100.1.0' || !pkg.tarball.includes('/@pnpm.e2e/foo')) {
      throw new Error(JSON.stringify(packages))
    }
    const level = process.env.TEST_LEVEL
    return level ? [{ level, package: pkg.name, description: 'blocked by policy', url: null }] : []
  },
}
",
    )
    .unwrap();
}

fn assert_blocked(workspace: &Path, args: &[&str], level: &str, reason: &str) {
    let output = pnpm_in(workspace)
        .with_args(args)
        .with_env("TEST_LEVEL", level)
        .with_env("CI", "true")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success() && stderr.contains(reason), "{output:?}");
    assert!(!workspace.join("node_modules/@pnpm.e2e/foo").exists());
}

#[test]
fn fresh_install_checks_the_scanner_before_linking() {
    let fixture = CommandTempCwd::init().add_mocked_registry();
    let workspace = &fixture.workspace;
    project(workspace);
    assert_blocked(workspace, &["install"], "fatal", "blocked by policy");
    assert_blocked(workspace, &["install"], "warn", "blocked by policy");
    assert_blocked(workspace, &["install"], "invalid", "Invalid scanner advisories");
    assert!(!workspace.join("pnpm-lock.yaml").exists());
}

#[test]
fn frozen_install_rechecks_the_locked_packages() {
    let fixture = CommandTempCwd::init().add_mocked_registry();
    let workspace = &fixture.workspace;
    project(workspace);
    pnpm_in(workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    assert_blocked(workspace, &["install", "--frozen-lockfile"], "fatal", "blocked by policy");
    pnpm_in(workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert!(workspace.join("node_modules/@pnpm.e2e/foo").exists());
}

#[test]
fn add_checks_transitive_packages_with_a_commonjs_scanner() {
    let fixture = CommandTempCwd::init().add_mocked_registry();
    let workspace = &fixture.workspace;
    fs::write(workspace.join("package.json"), "{}").unwrap();
    fs::write(workspace.join(".pnpmfile.cjs"), r"
exports.scanner = {
  version: '1',
  async scan({ packages }) {
    return packages.filter(pkg => pkg.name === '@pnpm.e2e/dep-of-pkg-with-1-dep')
      .map(pkg => ({ level: 'fatal', package: pkg.name, description: 'blocked transitive', url: null }))
  },
}
").unwrap();
    assert_blocked(
        workspace,
        &["add", "@pnpm.e2e/pkg-with-1-dep@100.0.0"],
        "fatal",
        "blocked transitive",
    );
    assert!(!workspace.join("node_modules/@pnpm.e2e/pkg-with-1-dep").exists());
}

#[test]
fn broken_scanners_fail_closed() {
    let fixture = CommandTempCwd::init().add_mocked_registry();
    let workspace = &fixture.workspace;
    project(workspace);
    for (scanner, reason) in [
        ("{ version: '2', scan() {} }", "Expected scanner.version"),
        ("{ version: '1', scan() { throw Error('scanner unavailable') } }", "scanner unavailable"),
        ("{ version: '1', scan() {} }", "Expected scanner.scan"),
    ] {
        fs::write(workspace.join("scanner.mjs"), format!("export const scanner = {scanner}"))
            .unwrap();
        assert_blocked(workspace, &["install"], "fatal", reason);
    }
}

#[test]
fn ci_scans_once_before_removing_the_existing_tree() {
    let fixture = CommandTempCwd::init().add_mocked_registry();
    let workspace = &fixture.workspace;
    project(workspace);
    pnpm_in(workspace)
        .with_arg("install")
        .assert()
        .success();
    let marker = workspace.join("node_modules/keep");
    fs::write(&marker, "keep").unwrap();
    let output = pnpm_in(workspace)
        .with_arg("ci")
        .with_env("TEST_LEVEL", "fatal")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("blocked by policy"), "{output:?}");
    assert!(marker.exists());

    fs::write(
        workspace.join("scanner.mjs"),
        r"
import { appendFileSync } from 'node:fs'
export const scanner = { version: '1', scan() {
  appendFileSync(new URL('./calls', import.meta.url), 'x')
  return []
} }
",
    )
    .unwrap();
    pnpm_in(workspace)
        .with_arg("ci")
        .assert()
        .success();
    assert_eq!(fs::read_to_string(workspace.join("calls")).unwrap(), "x");
    assert!(!marker.exists());
}

#[test]
fn dedupe_check_compares_lockfiles_without_scanning() {
    let fixture = CommandTempCwd::init().add_mocked_registry();
    let workspace = &fixture.workspace;
    project(workspace);
    pnpm_in(workspace)
        .with_arg("install")
        .assert()
        .success();
    pnpm_in(workspace)
        .with_args(["dedupe", "--check"])
        .with_env("TEST_LEVEL", "fatal")
        .assert()
        .success();
}
