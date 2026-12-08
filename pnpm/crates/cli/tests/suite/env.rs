//! `pnpm env` was removed. It fails instead of running a script or binary
//! named `env`.

use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use std::fs;

#[test]
fn env_fails_and_names_the_replacements() {
    for args in [&["env"][..], &["env", "use", "--global", "22"], &["env", "list"]] {
        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
        fs::write(workspace.join("package.json"), "{}").unwrap();
        let output = pacquet
            .with_env("PNPM_HOME", root.path().join("pnpm_home"))
            .with_env("PNPM_ENV_REMOVED_MARKER", "printed")
            .with_args(args)
            .output()
            .expect("run pacquet env");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);

        assert!(!output.status.success(), "{args:?} stdout={stdout}");
        assert!(stderr.contains("ERR_PNPM_ENV_REMOVED"), "{args:?} stderr={stderr}");
        assert!(stderr.contains("pnpm runtime set node"), "{args:?} stderr={stderr}");
        assert!(!stdout.contains("PNPM_ENV_REMOVED_MARKER"), "{args:?} stdout={stdout}");
    }
}
