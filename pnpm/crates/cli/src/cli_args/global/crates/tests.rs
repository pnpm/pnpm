use super::{
    CrateRecord,
    RECORD_FILE,
    bins::check_bins_free,
    check_crate_bin_conflicts,
    installed_crate,
    link_path,
    replaced_crate,
    split_crate_params,
};
use pnpm_cmd_shim::PackageBinSource;
use std::{
    fs,
    path::Path,
    sync::Arc,
};

fn record(name: &str, bins: &[&str]) -> CrateRecord {
    CrateRecord {
        name: name.to_string(),
        version: "1.0.0".to_string(),
        requirement: None,
        bins: bins
            .iter()
            .map(ToString::to_string)
            .collect(),
        rustup: None,
    }
}

fn install(global_pkg_dir: &Path, record: &CrateRecord) {
    let link = link_path(global_pkg_dir, &record.name);
    fs::create_dir_all(&link).unwrap();
    fs::write(link.join(RECORD_FILE), serde_json::to_vec(record).unwrap()).unwrap();
}

#[test]
fn crate_selectors_are_split_from_the_other_params() {
    let params =
        ["crate:ripgrep", "typescript", "pkg:cargo/fd-find@10.0.0", "rust"].map(str::to_string);
    let (crates, others) = split_crate_params(&params).unwrap();
    assert_eq!(crates, ["ripgrep", "fd-find"]);
    assert_eq!(others, ["typescript", "rust"]);
    assert!(split_crate_params(&["crate:".to_string()]).is_err());
}

#[test]
fn a_crate_is_found_by_any_spelling_of_its_name() {
    let dir = tempfile::tempdir().unwrap();
    install(dir.path(), &record("Cargo_Tool", &["cargo-tool"]));
    let installed = installed_crate(dir.path(), "cargo-tool").unwrap().unwrap();
    assert_eq!(installed.record.name, "Cargo_Tool");
    assert!(installed_crate(dir.path(), "cargo-other").unwrap().is_none());

    // A record that cannot be read is not an absent crate.
    fs::write(link_path(dir.path(), "cargo-tool").join(RECORD_FILE), "{").unwrap();
    assert!(installed_crate(dir.path(), "cargo-tool").is_err());
}

#[test]
fn a_crate_takes_only_free_bin_slots_and_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let bin_dir = dir.path().join("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    fs::write(bin_dir.join("rg"), "").unwrap();
    install(dir.path(), &record("ripgrep", &["rg"]));
    let previous = installed_crate(dir.path(), "ripgrep").unwrap();

    check_bins_free(&bin_dir, &record("ripgrep", &["rg", "rg-extra"]), previous.as_ref()).unwrap();
    let error = check_bins_free(&bin_dir, &record("other", &["rg"]), None).unwrap_err();
    assert!(error.to_string().contains(r#"binary "rg""#), "{error}");
}

#[test]
fn a_package_cannot_take_the_bin_of_a_crate() {
    let dir = tempfile::tempdir().unwrap();
    install(dir.path(), &record("ripgrep", &["rg"]));
    let package = |bin: &str| {
        let manifest = serde_json::json!({ "name": "pkg", "bin": { bin: "cli.js" } });
        [PackageBinSource::new(dir.path().join("pkg"), Arc::new(manifest))]
    };

    check_crate_bin_conflicts(dir.path(), &package("other")).unwrap();
    let error = check_crate_bin_conflicts(dir.path(), &package("rg")).unwrap_err();
    assert!(error.to_string().contains(r#""crate:ripgrep""#), "{error}");
}

#[test]
fn an_unreadable_record_leaves_the_bins_of_its_install_known() {
    let dir = tempfile::tempdir().unwrap();
    let link = link_path(dir.path(), "ripgrep");
    let exe = std::env::consts::EXE_SUFFIX;
    fs::create_dir_all(link.join("bin")).unwrap();
    fs::write(
        link.join("bin")
            .join(format!("rg{exe}")),
        "",
    )
    .unwrap();
    fs::write(link.join(RECORD_FILE), "{").unwrap();

    let replaced = replaced_crate(dir.path(), "ripgrep").unwrap().unwrap();
    assert_eq!(replaced.record.bins, ["rg"]);

    fs::remove_dir_all(link.join("bin")).unwrap();
    assert!(replaced_crate(dir.path(), "ripgrep").is_err());
}
