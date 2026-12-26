use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use std::process::Command;

/// The override case also proves that pnpm sets the option
/// `MIMALLOC_PURGE_DELAY` names.
#[test]
#[cfg_attr(
    not(all(
        any(target_os = "linux", target_os = "macos"),
        any(target_arch = "x86_64", target_arch = "aarch64"),
    )),
    ignore = "pnpm sets the option only where it uses mimalloc and can count its threads"
)]
fn purge_delay_is_short_unless_the_environment_sets_it() {
    for (setting, expected) in [(None, 100), (Some("1234"), 1234)] {
        let mut pnpm = Command::cargo_bin("pnpm")
            .expect("find the pnpm binary")
            .with_env("TRACE", "pnpm::allocator=debug")
            .with_env("TRACE_FORMAT", "json")
            .without_env("MIMALLOC_PURGE_DELAY")
            .with_args(["store", "path"]);
        if let Some(setting) = setting {
            pnpm = pnpm.with_env("MIMALLOC_PURGE_DELAY", setting);
        }
        let output = pnpm.output().expect("run pnpm");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains(&format!(r#""purge_delay":{expected},"#)),
            "MIMALLOC_PURGE_DELAY={setting:?}: {output:?}",
        );
    }
}
