use crate::{
    Command,
    LinkBinsOptions,
    PackageBinSource,
    ShimTarget,
    capabilities::DirCreation,
    link_bins::{
        linking_paths::LinkingPaths,
        native_executable::{
            NativeExecutable,
            has_record,
            link_native_executable,
            remove_native_executable,
            sync_native_executables,
        },
    },
    read_native_shim_target,
};
use std::{
    fs,
    path::{
        Path,
        PathBuf,
    },
};
use tempfile::{
    TempDir,
    tempdir,
};

struct Fixture {
    root: TempDir,
    bins: PathBuf,
    package: PathBuf,
    target: PathBuf,
    pnpm: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempdir().unwrap();
        let bins = root.path().join("node_modules/.bin");
        let package = root.path().join("node_modules/tool");
        let target = package.join("bin/tool.exe");
        let pnpm = root.path().join("pnpm.exe");
        fs::create_dir_all(&bins).unwrap();
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(package.join("package.json"), "{}").unwrap();
        fs::write(&target, "tool").unwrap();
        fs::write(&pnpm, "pnpm").unwrap();
        Fixture { root, bins, package, target, pnpm }
    }

    fn link(&self, native_shim_source: &Path) {
        link_native_executable(&NativeExecutable {
            shim_path: &self.bins.join("tool"),
            target_path: &self.target,
            recorded_target: Path::new("../tool/bin/tool.exe"),
            package_dir: &self.package,
            native_shim_source,
        })
        .unwrap();
    }

    fn executable(&self) -> PathBuf {
        self.bins.join("tool.exe")
    }

    fn is_recorded(&self) -> bool {
        has_record(&self.bins, "tool")
    }

    fn recorded_target(&self) -> Option<ShimTarget> {
        read_native_shim_target(&self.bins, "tool").unwrap()
    }
}

fn is_same_file(first: &Path, second: &Path) -> bool {
    same_file::is_same_file(first, second).unwrap()
}

#[test]
fn a_target_with_files_beside_it_gets_a_link_of_pnpm() {
    let fixture = Fixture::new();
    fs::write(fixture.package.join("bin/tool.dll"), "library").unwrap();

    fixture.link(&fixture.pnpm);

    assert!(is_same_file(&fixture.executable(), &fixture.pnpm));
    assert_eq!(
        fixture.recorded_target(),
        Some(ShimTarget::Executable("../tool/bin/tool.exe".into())),
    );
}

#[test]
fn the_only_file_of_a_package_is_linked_itself() {
    let fixture = Fixture::new();
    let own_bins = fixture.package.join("node_modules/.bin");
    fs::create_dir_all(&own_bins).unwrap();
    fs::write(own_bins.join("tool.cmd"), "shim").unwrap();

    fixture.link(&fixture.pnpm);

    assert!(is_same_file(&fixture.executable(), &fixture.target));
    assert_eq!(fixture.recorded_target(), None);
    assert!(fixture.bins.join(".pnpm-exe-link-v1-tool").exists());
}

#[test]
fn a_package_that_gains_a_file_moves_to_a_link_of_pnpm() {
    let fixture = Fixture::new();
    fixture.link(&fixture.pnpm);
    fs::write(fixture.package.join("README.md"), "readme").unwrap();

    fixture.link(&fixture.pnpm);

    assert!(is_same_file(&fixture.executable(), &fixture.pnpm));
    assert!(fixture.recorded_target().is_some());
    assert!(!fixture.bins.join(".pnpm-exe-link-v1-tool").exists());
}

#[test]
fn a_link_that_cannot_be_made_leaves_no_executable() {
    let fixture = Fixture::new();
    fs::write(fixture.package.join("README.md"), "readme").unwrap();
    let missing = fixture.root.path().join("missing/pnpm.exe");

    fixture.link(&missing);

    assert!(!fixture.executable().exists());
    assert!(!fixture.is_recorded());
}

#[test]
fn an_executable_that_runs_the_target_survives_a_link_that_cannot_be_made() {
    let fixture = Fixture::new();
    fs::write(fixture.package.join("README.md"), "readme").unwrap();
    fixture.link(&fixture.pnpm);
    let missing = fixture.root.path().join("missing/pnpm.exe");

    fixture.link(&missing);

    assert!(is_same_file(&fixture.executable(), &fixture.pnpm));
    assert!(fixture.recorded_target().is_some());
}

#[test]
fn removing_takes_the_executable_and_its_recorded_target() {
    let fixture = Fixture::new();
    fixture.link(&fixture.pnpm);

    remove_native_executable(&fixture.bins.join("tool")).unwrap();

    assert!(!fixture.executable().exists());
    assert!(!fixture.is_recorded());
}

#[test]
fn an_executable_with_no_recorded_target_is_not_removed() {
    let fixture = Fixture::new();
    fs::write(fixture.executable(), "not pnpm's").unwrap();

    remove_native_executable(&fixture.bins.join("tool")).unwrap();

    assert!(fixture.executable().exists());
}

/// The package is on one drive and pnpm on another, and the package has
/// gained a file since its executable was linked as it is.
#[test]
fn a_link_of_the_target_does_not_survive_a_link_of_pnpm_that_cannot_be_made() {
    let fixture = Fixture::new();
    fixture.link(&fixture.pnpm);
    fs::write(fixture.package.join("bin/tool.dll"), "library").unwrap();
    let missing = fixture.root.path().join("missing/pnpm.exe");

    fixture.link(&missing);

    assert!(!fixture.executable().exists());
    assert!(!fixture.is_recorded());
}

#[test]
fn an_executable_with_no_recorded_target_is_not_replaced() {
    let fixture = Fixture::new();
    fs::write(fixture.executable(), "not pnpm's").unwrap();

    fixture.link(&fixture.pnpm);

    assert_eq!(fs::read_to_string(fixture.executable()).unwrap(), "not pnpm's");
    assert!(!fixture.is_recorded());
}

/// A directory stands in for an `.exe` that is in use: it can be neither
/// replaced nor removed.
#[test]
fn a_link_of_pnpm_that_cannot_be_replaced_runs_the_new_target() {
    let fixture = Fixture::new();
    let old_target = ShimTarget::Executable("../old/tool.exe".into());
    crate::write_native_shim_target(&fixture.bins, "tool", &old_target).unwrap();
    fs::create_dir(fixture.executable()).unwrap();
    fs::write(fixture.executable().join("in-use"), "").unwrap();

    fixture.link(&fixture.pnpm);

    assert_eq!(
        fixture.recorded_target(),
        Some(ShimTarget::Executable("../tool/bin/tool.exe".into())),
    );
    assert!(!fixture.bins.join(".pnpm-exe-link-v1-tool").exists());
}

impl Fixture {
    fn sync(&self, bin: &serde_json::Value) {
        let package = PackageBinSource::new(
            self.package.clone(),
            std::sync::Arc::new(serde_json::json!({"name": "tool", "bin": bin})),
        );
        let linked: Vec<_> = bin
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, path)| {
                let command = Command {
                    name: name.clone(),
                    path: self.package.join(path.as_str().unwrap()),
                    precalculated_runtime: None,
                };
                (command, &package)
            })
            .collect();
        let options = LinkBinsOptions::default();
        let paths = LinkingPaths::new(&self.bins, DirCreation::Unknown, &options).unwrap();
        sync_native_executables(&linked, &paths, &options, &self.pnpm).unwrap();
    }
}

#[test]
fn a_target_that_stops_being_an_executable_loses_its_executable() {
    let fixture = Fixture::new();
    fixture.sync(&serde_json::json!({"tool": "bin/tool.exe"}));
    assert!(fixture.executable().exists());

    fixture.sync(&serde_json::json!({"tool": "cli.js"}));

    assert!(!fixture.executable().exists());
    assert!(!fixture.is_recorded());
}

#[test]
fn a_command_named_like_the_executable_keeps_that_file() {
    let fixture = Fixture::new();
    fs::write(fixture.executable(), "the shim of the tool.exe command").unwrap();

    fixture.sync(&serde_json::json!({"tool": "bin/tool.exe", "tool.exe": "cli.js"}));

    assert_eq!(
        fs::read_to_string(fixture.executable()).unwrap(),
        "the shim of the tool.exe command",
    );
    assert!(!fixture.is_recorded());
}

/// A pnpm executable that is the target would take a native shim's target
/// beside its link for its own.
#[test]
fn a_link_of_the_target_has_no_native_shim_target_beside_it() {
    let fixture = Fixture::new();
    fs::write(fixture.package.join("README.md"), "readme").unwrap();
    fixture.link(&fixture.pnpm);
    fs::remove_file(fixture.package.join("README.md")).unwrap();

    fixture.link(&fixture.pnpm);

    assert!(is_same_file(&fixture.executable(), &fixture.target));
    assert_eq!(fixture.recorded_target(), None);
}

#[test]
fn a_command_named_like_a_recorded_executable_takes_the_file_over() {
    let fixture = Fixture::new();
    fixture.sync(&serde_json::json!({"tool": "bin/tool.exe"}));
    fs::write(fixture.executable(), "the shim of the tool.exe command").unwrap();

    fixture.sync(&serde_json::json!({"tool.exe": "cli.js"}));
    fixture.sync(&serde_json::json!({"tool": "bin/tool.exe"}));

    assert_eq!(
        fs::read_to_string(fixture.executable()).unwrap(),
        "the shim of the tool.exe command",
    );
    assert!(!fixture.is_recorded());
}

/// A record that is a symlink is replaced, not written through.
#[cfg(unix)]
#[test]
fn a_record_that_is_a_dangling_symlink_is_not_followed() {
    let fixture = Fixture::new();
    let outside = fixture.root.path().join("outside");
    let record = fixture.bins.join(".pnpm-exe-link-v1-tool");
    std::os::unix::fs::symlink(&outside, &record).unwrap();

    fixture.link(&fixture.pnpm);

    assert!(!outside.exists());
    assert!(
        record
            .symlink_metadata()
            .unwrap()
            .is_file(),
    );
}
