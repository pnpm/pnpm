use super::{
    super::locks::try_package_manager_env_lock,
    disproves_record,
    forget_global_record,
};
use crate::cli_args::self_update::SelfUpdateError;
use miette::Context;
use pnpm_config::Config;
use pnpm_lockfile::EnvLockfile;
use pnpm_store_dir::StoreDir;
use std::{
    fs,
    path::Path,
};
use tempfile::TempDir;

fn record(env_root: &Path, integrity_char: char) -> EnvLockfile {
    let integrity = format!("sha512-{}==", integrity_char.to_string().repeat(86));
    let env_document = format!(
        "---\nlockfileVersion: '9.0'\n\nimporters:\n\n  .:\n    configDependencies: {{}}\n    packageManagerDependencies:\n      pnpm:\n        specifier: 9.3.0\n        version: 9.3.0\n\npackages:\n\n  pnpm@9.3.0:\n    resolution: {{integrity: {integrity}}}\n\nsnapshots:\n\n  pnpm@9.3.0: {{}}\n---\n",
    );
    fs::write(env_root.join("pnpm-lock.yaml"), env_document).expect("write the record");
    EnvLockfile::read(env_root).expect("read the record").expect("the record exists")
}

#[test]
fn only_an_identity_mismatch_disproves_a_record() {
    let wrapped = |error: SelfUpdateError| {
        Err::<(), _>(miette::Report::new(error)).wrap_err("verify the identity").unwrap_err()
    };
    let message = || "message".to_string();

    let mismatch = wrapped(SelfUpdateError::EngineIdentityMismatch { message: message() });
    let unverifiable = wrapped(SelfUpdateError::EngineIdentityUnverifiable { message: message() });

    assert!(disproves_record(&mismatch));
    assert!(!disproves_record(&unverifiable), "an unreachable registry proves nothing");
    assert!(!disproves_record(&miette::miette!("the download failed")));
}

#[test]
fn only_the_record_that_failed_is_forgotten() {
    let root = TempDir::new().expect("tmp dir");
    let config =
        Config { store_dir: StoreDir::new(root.path().join("store")), ..Config::default() };
    let path = root.path().join("pnpm-lock.yaml");
    let failed = record(root.path(), 'A');
    let corrected = record(root.path(), 'Q');

    forget_global_record(&config, root.path(), &failed);
    assert!(path.exists(), "the record another process corrected stays");

    let lock = try_package_manager_env_lock(&config, root.path()).expect("lock the record");
    forget_global_record(&config, root.path(), &corrected);
    assert!(path.exists(), "a record another process may be writing stays");
    drop(lock);

    forget_global_record(&config, root.path(), &corrected);
    assert!(!path.exists(), "the record that failed goes");
}
