use pnpm_config::GLOBAL_CONFIG_YAML_FILENAME;

use super::{
    CargoLogin,
    Host,
    persist_login,
    support::opts,
};

#[test]
fn a_failed_cargo_write_removes_an_auth_ini_that_did_not_exist_before() {
    let dir = tempfile::TempDir::new().unwrap();
    let config_dir = dir.path().join("config");
    std::fs::create_dir(&config_dir).unwrap();
    let cargo_home = dir.path().join("cargo");
    std::fs::create_dir(&cargo_home).unwrap();
    // The cargo credential write fails: `credentials.toml` is a directory.
    std::fs::create_dir(cargo_home.join("credentials.toml")).unwrap();
    let mut options = opts("https://registry.npmjs.org/", &config_dir);
    options.cargo = Some(CargoLogin { registry: "crates-io", home: &cargo_home });

    assert!(persist_login::<Host>(&options, "https://registry.npmjs.org/", "tok").is_err());
    assert!(!config_dir.join("auth.ini").exists());
    assert!(!config_dir.join(GLOBAL_CONFIG_YAML_FILENAME).exists());
}

#[test]
fn a_failed_cargo_write_restores_the_prior_auth_ini_contents() {
    let dir = tempfile::TempDir::new().unwrap();
    let config_dir = dir.path().join("config");
    std::fs::create_dir(&config_dir).unwrap();
    std::fs::write(config_dir.join("auth.ini"), "//registry.npmjs.org/:_authToken=old\n").unwrap();
    let cargo_home = dir.path().join("cargo");
    std::fs::create_dir(&cargo_home).unwrap();
    std::fs::create_dir(cargo_home.join("credentials.toml")).unwrap();
    let mut options = opts("https://registry.npmjs.org/", &config_dir);
    options.cargo = Some(CargoLogin { registry: "crates-io", home: &cargo_home });

    assert!(persist_login::<Host>(&options, "https://registry.npmjs.org/", "tok").is_err());
    assert_eq!(
        std::fs::read_to_string(config_dir.join("auth.ini")).unwrap(),
        "//registry.npmjs.org/:_authToken=old\n",
    );
}
