use super::super::{
    LinkBinsOptions,
    link_bins,
};
use crate::capabilities::Host;
use serde_json::json;
use std::{
    fs,
    fs::{
        create_dir_all,
        read_to_string,
        write as write_file,
    },
    time::{
        Duration,
        SystemTime,
    },
};
use tempfile::tempdir;

#[test]
fn forced_refresh_preserves_unchanged_shims() {
    let directory = tempdir().unwrap();
    let modules = directory.path().join("node_modules");
    for name in ["changed", "stable"] {
        let package = modules.join(name);
        create_dir_all(&package).unwrap();
        write_file(
            package.join("package.json"),
            json!({"name": name, "bin": "cli.js"}).to_string(),
        )
        .unwrap();
        write_file(package.join("cli.js"), "#!/usr/bin/env node\n").unwrap();
    }
    let bins = modules.join(".bin");
    link_bins::<Host>(&modules, &bins, &LinkBinsOptions::default()).unwrap();
    let unchanged = bins.join("stable");
    let timestamp = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
    fs::File::options()
        .write(true)
        .open(&unchanged)
        .unwrap()
        .set_modified(timestamp)
        .unwrap();
    let original = read_to_string(bins.join("changed")).unwrap();
    write_file(modules.join("changed/cli.js"), "#!/usr/bin/env node --no-warnings\n").unwrap();
    link_bins::<Host>(
        &modules,
        &bins,
        &LinkBinsOptions { force: true, ..LinkBinsOptions::default() },
    )
    .unwrap();
    assert_eq!(
        fs::metadata(&unchanged)
            .unwrap()
            .modified()
            .unwrap(),
        timestamp,
    );
    let refreshed = read_to_string(bins.join("changed")).unwrap();
    assert_ne!(refreshed, original);
    assert!(refreshed.contains("--no-warnings"), "refreshed shim: {refreshed}");
}

/// A shim written before pnpm dropped shebangs with shell syntax still points
/// at the right target, so a warm relink has to compare its `exec` lines, with
/// or without `preferSymlinkedExecutables`.
#[cfg(unix)]
#[test]
fn relink_replaces_a_shim_that_embeds_a_rejected_shebang() {
    use crate::shim::{
        ScriptRuntime,
        generate_sh_shim,
    };
    use std::os::unix::fs::PermissionsExt;

    for prefer_symlinked_executables in [false, true] {
        let directory = tempdir().unwrap();
        let modules = directory.path().join("node_modules");
        let package = modules.join("tool");
        create_dir_all(&package).unwrap();
        write_file(
            package.join("package.json"),
            json!({"name": "tool", "bin": "cli.js"}).to_string(),
        )
        .unwrap();
        let target = package.join("cli.js");
        write_file(&target, "#!/usr/bin/env node $(touch pwned)\n").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
        let bins = modules.join(".bin");
        create_dir_all(&bins).unwrap();
        let shim = bins.join("tool");
        let rejected = ScriptRuntime {
            env: Vec::new(),
            prog: Some("node".to_string()),
            args: " $(touch pwned)".to_string(),
        };
        let outdated = generate_sh_shim(&target, &shim, Some(&rejected), &[], None);
        write_file(&shim, &outdated).unwrap();

        let options =
            LinkBinsOptions { prefer_symlinked_executables, ..LinkBinsOptions::default() };
        link_bins::<Host>(&modules, &bins, &options).unwrap();

        let refreshed = read_to_string(&shim).unwrap();
        assert!(
            !refreshed.contains("touch pwned"),
            "prefer_symlinked_executables={prefer_symlinked_executables}, shim: {refreshed}",
        );
    }
}
