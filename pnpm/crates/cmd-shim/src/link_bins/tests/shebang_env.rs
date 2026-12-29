//! Variables a shebang such as `#!/usr/bin/env -S KEY=value node` assigns
//! reach the bin when it runs through its shim.

use super::super::{
    LinkBinsOptions,
    PackageBinSource,
    link_bins_of_packages,
};
use crate::capabilities::Host;
use command_extra::CommandExtra;
use pnpm_testing_utils::spawn::output_retrying_busy;
use serde_json::{
    Value,
    json,
};
use std::{
    fs,
    path::{
        Path,
        PathBuf,
    },
    process::Command,
    sync::Arc,
    time::{
        Duration,
        SystemTime,
    },
};
use tempfile::{
    TempDir,
    tempdir,
};

const PRINT_ENV_AND_ARGV: &str = "console.log(JSON.stringify({ first: process.env.SHIM_FIRST, second: process.env.SHIM_SECOND, nodeOptions: process.env.NODE_OPTIONS, execArgv: process.execArgv, argv: process.argv.slice(2) }))\n";

/// A package whose bin `tool` starts with `shebang`, linked into `.bin`.
struct LinkedTool {
    root: TempDir,
}

impl LinkedTool {
    fn new(shebang: &str) -> Self {
        let tool = Self { root: tempdir().unwrap() };
        fs::create_dir(tool.package()).unwrap();
        tool.relink(shebang);
        tool
    }

    fn package(&self) -> PathBuf {
        self.root.path().join("tool")
    }

    fn bins(&self) -> PathBuf {
        self.root.path().join(".bin")
    }

    fn relink(&self, shebang: &str) {
        fs::write(self.package().join("cli.js"), format!("{shebang}\n{PRINT_ENV_AND_ARGV}"))
            .unwrap();
        let manifest = Arc::new(json!({"name": "tool", "bin": "cli.js"}));
        let packages = [PackageBinSource::new(self.package(), manifest)];
        link_bins_of_packages::<Host>(&packages, &self.bins(), &LinkBinsOptions::default())
            .unwrap();
    }
}

fn run(program: &Path, args: &[&str]) -> Value {
    run_command(Command::new(program).with_args(args).without_env("NODE_OPTIONS"))
}

fn run_command(command: Command) -> Value {
    let output =
        output_retrying_busy(&mut command.without_env("SHIM_FIRST").without_env("SHIM_SECOND"));
    eprintln!("{output:?}");
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
#[cfg_attr(not(unix), ignore = "the shim shebang is /bin/sh")]
fn shebang_assignments_reach_the_bin() {
    let tool = LinkedTool::new(
        "#!/usr/bin/env -S SHIM_FIRST=1 SHIM_SECOND=--flag=a:*,@b/?c=(d)&e=50%;~ node --no-warnings",
    );
    assert_eq!(
        run(&tool.bins().join("tool"), &["two words", "$HOME"]),
        json!({
            "first": "1",
            "second": "--flag=a:*,@b/?c=(d)&e=50%;~",
            "execArgv": ["--no-warnings"],
            "argv": ["two words", "$HOME"],
        }),
    );
}

/// pnpm passes module loaders and the `nodeOptions` setting in `NODE_OPTIONS`.
#[test]
#[cfg_attr(not(unix), ignore = "the shim shebang is /bin/sh")]
fn shebang_node_options_extend_the_callers() {
    let tool = LinkedTool::new("#!/usr/bin/env -S NODE_OPTIONS=--no-warnings node");
    let shim = tool.bins().join("tool");
    assert_eq!(run(&shim, &[])["nodeOptions"], "--no-warnings");
    assert_eq!(
        run_command(Command::new(&shim).with_env("NODE_OPTIONS", r#"--title="a b""#))["nodeOptions"],
        r#"--title="a b" --no-warnings"#,
    );
}

/// The target marker and the `exec` lines are the same with and without the
/// assignments, so neither tells an outdated shim apart.
#[test]
#[cfg_attr(not(unix), ignore = "the shim shebang is /bin/sh")]
fn relink_follows_changed_shebang_assignments() {
    let tool = LinkedTool::new("#!/usr/bin/env node");
    let shim = tool.bins().join("tool");
    assert_eq!(run(&shim, &[])["first"], Value::Null);

    tool.relink("#!/usr/bin/env -S SHIM_FIRST=1 node");
    assert_eq!(run(&shim, &[])["first"], "1");

    tool.relink("#!/usr/bin/env -S SHIM_FIRST=2 node");
    assert_eq!(run(&shim, &[])["first"], "2");

    tool.relink("#!/usr/bin/env node");
    assert_eq!(run(&shim, &[])["first"], Value::Null);
}

/// The `NODE_PATH` of the shebang is not the block a linker with extra
/// `node_modules` directories writes, which a relink without them removes.
#[test]
fn relink_keeps_a_shim_whose_shebang_sets_node_path() {
    let shebang = "#!/usr/bin/env -S NODE_PATH=lib node";
    let tool = LinkedTool::new(shebang);
    let shim = tool.bins().join("tool");
    assert!(fs::read_to_string(&shim).unwrap().contains("export NODE_PATH='lib'"));
    let timestamp = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
    fs::File::options()
        .write(true)
        .open(&shim)
        .unwrap()
        .set_modified(timestamp)
        .unwrap();

    tool.relink(shebang);
    assert_eq!(
        fs::metadata(&shim)
            .unwrap()
            .modified()
            .unwrap(),
        timestamp,
    );
}
