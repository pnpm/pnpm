use crate::support::{
    RELEASE_NAR_HASH,
    RELEASE_STORE_PATH,
    Remote,
    SYSTEM,
    Served,
    release_archive,
};
use pnpz::{
    archive::ArchiveError,
    binary_cache::CacheError,
    install::{
        InstallError,
        install_closure,
    },
    lockfile::Lockfile,
    manifest::{
        Group,
        Manifest,
    },
    project::{
        LockError,
        is_up_to_date,
        lock,
    },
    store::Store,
};
use pnpz_nix_store::StorePath;
use pretty_assertions::assert_eq;
use std::{
    fs,
    os::unix::fs::PermissionsExt as _,
};

fn manifest(specs: &[&str]) -> Manifest {
    let mut manifest = Manifest::default();
    for spec in specs {
        manifest.add(spec, Group::Runtime).unwrap();
    }
    manifest
}

fn systems() -> Vec<String> {
    vec![SYSTEM.to_string()]
}

async fn locked(remote: &Remote, manifest: &Manifest) -> Result<Lockfile, LockError> {
    lock(manifest, None, &systems(), &remote.remotes(), &remote.store()).await
}

async fn installed(remote: &Remote, lockfile: &Lockfile) -> Result<Vec<String>, InstallError> {
    installed_into(remote, &remote.store(), lockfile).await
}

async fn installed_into(
    remote: &Remote,
    store: &Store,
    lockfile: &Lockfile,
) -> Result<Vec<String>, InstallError> {
    let fetched = std::sync::Mutex::new(Vec::new());
    let plan = (&lockfile.closures[SYSTEM], &lockfile.archives(SYSTEM));
    install_closure(&remote.remotes(), store, plan, |path, _| {
        fetched
            .lock()
            .unwrap()
            .push(path.name().to_string());
    })
    .await?;
    let mut fetched = fetched.into_inner().unwrap();
    fetched.sort();
    Ok(fetched)
}

fn tool_script(store: &Store, path: &StorePath) -> String {
    fs::read_to_string(
        store
            .location_of(path)
            .join("bin")
            .join(path.name()),
    )
    .unwrap()
}

/// The entries of the store directory, which include any staging leftovers.
fn store_entries(store: &Store) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(store.root().join("store"))
        .unwrap()
        .map(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn locks_and_installs_a_package_with_its_closure() {
    let mut remote = Remote::start().await;
    let (libc, _) = remote.add_path("libc", "libc", &[], Served::Xz).await;
    let (shared, _) = remote.add_path("shared", "shared", &[&libc], Served::Uncompressed).await;
    let self_reference = crate::support::store_path("tool-1.2.3");
    let (tool, _) =
        remote.add_path("tool-1.2.3", "ran", &[&shared, &libc, &self_reference], Served::Zstd)
            .await;
    remote.add_package("tool", "1.2.3", &tool).await;

    let manifest = manifest(&["tool@1.2"]);
    let lockfile = locked(&remote, &manifest).await.unwrap();

    let package = &lockfile.packages["tool"];
    assert_eq!((package.specifier.as_str(), package.version.as_str()), ("1.2", "1.2.3"));
    assert_eq!(
        package.systems[SYSTEM]
            .outputs()
            .values()
            .collect::<Vec<_>>(),
        [&tool],
    );
    let mut closure: Vec<&StorePath> = lockfile.closures[SYSTEM].keys().collect();
    closure.sort_by_key(|path| path.name());
    assert_eq!(closure, [&libc, &shared, &tool]);
    assert!(is_up_to_date(&manifest, &lockfile, &systems()));

    assert_eq!(installed(&remote, &lockfile).await.unwrap(), ["libc", "shared", "tool-1.2.3"]);
    let store = remote.store();
    assert_eq!(tool_script(&store, &tool), "#!/bin/sh\necho ran\n");
    assert_eq!(tool_script(&store, &libc), "#!/bin/sh\necho libc\n");
    assert_eq!(store_entries(&store).len(), 3);
}

#[tokio::test]
async fn a_second_install_downloads_nothing() {
    let mut remote = Remote::start().await;
    let (tool, archive) = remote.add_path("tool", "ran", &[], Served::Zstd).await;
    remote.add_package("tool", "1.0.0", &tool).await;
    let lockfile = locked(&remote, &manifest(&["tool"])).await.unwrap();

    assert_eq!(installed(&remote, &lockfile).await.unwrap(), ["tool"]);
    assert_eq!(installed(&remote, &lockfile).await.unwrap(), Vec::<String>::new());
    archive.expect(1).assert_async().await;
}

#[tokio::test]
async fn an_unchanged_manifest_keeps_its_locked_versions() {
    let mut remote = Remote::start().await;
    let (tool, _) = remote.add_path("tool", "ran", &[], Served::Zstd).await;
    let catalog_entry = remote.add_package("tool", "1.0.0", &tool).await;
    let manifest = manifest(&["tool"]);
    let first = locked(&remote, &manifest).await.unwrap();

    let second = lock(&manifest, Some(&first), &systems(), &remote.remotes(), &remote.store())
        .await
        .unwrap();

    assert_eq!(second, first);
    catalog_entry.expect(1).assert_async().await;
}

#[tokio::test]
async fn moving_a_package_to_another_group_keeps_its_locked_version() {
    let mut remote = Remote::start().await;
    let (tool, _) = remote.add_path("tool", "ran", &[], Served::Zstd).await;
    let catalog_entry = remote.add_package("tool", "1.0.0", &tool).await;
    let first = locked(&remote, &manifest(&["tool"])).await.unwrap();
    let mut moved = manifest(&[]);
    moved.add("tool", Group::Development).unwrap();
    assert!(!is_up_to_date(&moved, &first, &systems()));

    let second = lock(&moved, Some(&first), &systems(), &remote.remotes(), &remote.store())
        .await
        .unwrap();

    assert!(is_up_to_date(&moved, &second, &systems()));
    assert_eq!(second.packages["tool"].group, Group::Development);
    assert_eq!(second.packages["tool"].systems, first.packages["tool"].systems);
    assert_eq!(second.closures, first.closures);
    catalog_entry.expect(1).assert_async().await;
}

#[tokio::test]
async fn a_changed_manifest_is_not_up_to_date() {
    let mut remote = Remote::start().await;
    let (tool, _) = remote.add_path("tool", "ran", &[], Served::Zstd).await;
    remote.add_package("tool", "1.0.0", &tool).await;
    let lockfile = locked(&remote, &manifest(&["tool"])).await.unwrap();

    assert!(!is_up_to_date(&manifest(&["tool@2"]), &lockfile, &systems()));
    assert!(!is_up_to_date(&manifest(&["tool", "other"]), &lockfile, &systems()));
    assert!(!is_up_to_date(&manifest(&[]), &lockfile, &systems()));
    assert!(!is_up_to_date(&manifest(&["tool"]), &lockfile, &["aarch64-darwin".to_string()]));
}

#[tokio::test]
async fn rejects_an_archive_that_differs_from_its_signed_hash() {
    let mut remote = Remote::start().await;
    let (tool, _) = remote.add_path("tool", "ran", &[], Served::Tampered).await;
    remote.add_package("tool", "1.0.0", &tool).await;
    let lockfile = locked(&remote, &manifest(&["tool"])).await.unwrap();

    let error = installed(&remote, &lockfile).await.unwrap_err();

    assert!(matches!(error, InstallError::Cache(CacheError::HashMismatch { .. })), "{error}");
    assert_eq!(store_entries(&remote.store()), Vec::<String>::new());
}

#[tokio::test]
async fn rejects_a_path_signed_by_an_untrusted_key() {
    let mut remote = Remote::start().await;
    let (tool, _) = remote.add_path("tool", "ran", &[], Served::UntrustedSignature).await;
    remote.add_package("tool", "1.0.0", &tool).await;

    let error = locked(&remote, &manifest(&["tool"])).await.unwrap_err();

    assert!(matches!(error, LockError::Cache(CacheError::Untrusted(_))), "{error}");
    assert!(error.to_string().contains("someone-else-1"), "{error}");
}

#[tokio::test]
async fn rejects_a_cache_whose_hash_differs_from_the_lockfile() {
    let mut remote = Remote::start().await;
    let (tool, _) = remote.add_path("tool", "ran", &[], Served::Zstd).await;
    remote.add_package("tool", "1.0.0", &tool).await;
    let lockfile = locked(&remote, &manifest(&["tool"])).await.unwrap();

    // The cache now serves a validly signed, different build of the path.
    let mut republished = Remote::start().await;
    republished.add_path("tool", "rebuilt", &[], Served::Zstd).await;

    let error = installed(&republished, &lockfile).await.unwrap_err();

    assert!(matches!(error, InstallError::LockedHashMismatch { .. }), "{error}");
    assert_eq!(store_entries(&republished.store()), Vec::<String>::new());
}

#[tokio::test]
async fn reports_a_package_the_catalog_lacks_and_a_path_the_cache_lacks() {
    let mut remote = Remote::start().await;
    remote.server
        .mock("GET", mockito::Matcher::Any)
        .with_status(404)
        .create_async()
        .await;
    let error = locked(&remote, &manifest(&["missing"])).await.unwrap_err();
    assert_eq!(error.to_string(), "the catalog has no package missing@latest");

    let mut remote = Remote::start().await;
    remote.add_package("tool", "1.0.0", &crate::support::store_path("tool")).await;
    let narinfo = mockito::Matcher::Regex(r"\.narinfo$".to_string());
    remote.server
        .mock("GET", narinfo)
        .with_status(404)
        .create_async()
        .await;
    let error = locked(&remote, &manifest(&["tool"])).await.unwrap_err();
    assert!(matches!(error, LockError::Cache(CacheError::NotFound { .. })), "{error}");
}

#[tokio::test]
async fn reports_a_package_with_no_build_for_the_system() {
    let mut remote = Remote::start().await;
    let (tool, _) = remote.add_path("tool", "ran", &[], Served::Zstd).await;
    remote.add_package("tool", "1.0.0", &tool).await;

    let systems = ["riscv64-linux".to_string()];
    let error = lock(&manifest(&["tool"]), None, &systems, &remote.remotes(), &remote.store())
        .await
        .unwrap_err();

    assert_eq!(error.to_string(), "the catalog has no build of tool@latest for riscv64-linux");
}

/// A manifest whose only package is `tool` 1.2.3, from the archive at `url`.
fn archive_manifest(url: &str, sha256: &str) -> Manifest {
    let temp = tempfile::TempDir::new().unwrap();
    let text = format!(
        "packages:\n- name: tool\n  version: 1.2.3\n  archives:\n    {SYSTEM}:\n      url: {url}\n      sha256: {sha256}\n",
    );
    fs::write(temp.path().join("pnpz.yaml"), text).unwrap();
    Manifest::load(temp.path()).unwrap()
}

#[tokio::test]
async fn locks_and_installs_a_package_from_an_archive() {
    let mut remote = Remote::start().await;
    let (url, sha256, download) =
        remote.add_archive("tool.tar.gz", release_archive("tool-1.2.3-linux-x64")).await;
    let manifest = archive_manifest(&url, &sha256);

    let lockfile = locked(&remote, &manifest).await.unwrap();

    let tool = StorePath::from_absolute(RELEASE_STORE_PATH).unwrap();
    let package = &lockfile.packages["tool"];
    assert_eq!((package.specifier.as_str(), package.version.as_str()), ("1.2.3", "1.2.3"));
    assert_eq!(package.systems[SYSTEM].outputs(), &[("out".to_string(), tool.clone())].into());
    assert_eq!(package.systems[SYSTEM].archive().map(|archive| archive.url.as_str()), Some(&*url));
    let entry = &lockfile.closures[SYSTEM][&tool];
    assert_eq!((entry.nar_hash.to_sri().as_str(), &entry.references), (RELEASE_NAR_HASH, &vec![]));
    assert!(is_up_to_date(&manifest, &lockfile, &systems()));

    let store = remote.store();
    assert_eq!(store_entries(&store), [tool.base_name()]);
    let unpacked = store.location_of(&tool);
    assert_eq!(fs::read_to_string(unpacked.join("bin/hello")).unwrap(), "#!/bin/sh\necho hi\n");
    assert_eq!(fs::read_link(unpacked.join("link")).unwrap().to_str(), Some("bin/hello"));
    let mode = |path: &str| {
        fs::metadata(unpacked.join(path))
            .unwrap()
            .permissions()
            .mode()
            & 0o7777
    };
    assert_eq!((mode("bin/hello"), mode("README"), mode("bin")), (0o555, 0o444, 0o555));

    assert_eq!(installed(&remote, &lockfile).await.unwrap(), Vec::<String>::new());
    let relocked = lock(&manifest, Some(&lockfile), &systems(), &remote.remotes(), &store)
        .await
        .unwrap();
    assert_eq!(relocked, lockfile);
    download.expect(1).assert_async().await;

    let fresh = Store::at(store.root().with_file_name("fresh")).unwrap();
    assert_eq!(installed_into(&remote, &fresh, &lockfile).await.unwrap(), ["tool-1.2.3"]);
    assert_eq!(store_entries(&fresh), [tool.base_name()]);
}

#[tokio::test]
async fn an_archive_names_its_store_path_by_what_it_holds() {
    let mut remote = Remote::start().await;
    let (url, sha256, _) =
        remote.add_archive("renamed.tar.gz", release_archive("another-wrapper")).await;

    let lockfile = locked(&remote, &archive_manifest(&url, &sha256)).await.unwrap();

    let path = lockfile.packages["tool"].systems[SYSTEM].primary_output().unwrap();
    assert_eq!(path.to_string(), RELEASE_STORE_PATH);
}

#[tokio::test]
async fn rejects_an_archive_with_another_hash_than_the_manifest_names() {
    let mut remote = Remote::start().await;
    let (url, _, _) = remote.add_archive("tool.tar.gz", release_archive("tool")).await;

    let error = locked(&remote, &archive_manifest(&url, &"0".repeat(64))).await.unwrap_err();

    let is_mismatch = matches!(error, LockError::Archive(ArchiveError::HashMismatch { .. }));
    assert!(is_mismatch, "{error}");
    assert_eq!(store_entries(&remote.store()), Vec::<String>::new());
}

#[tokio::test]
async fn rejects_a_download_that_is_not_an_archive() {
    let mut remote = Remote::start().await;
    let (url, sha256, _) =
        remote.add_archive("tool.tar.gz", b"<html>moved</html>".repeat(64)).await;

    let error = locked(&remote, &archive_manifest(&url, &sha256)).await.unwrap_err();

    assert!(matches!(error, LockError::Archive(ArchiveError::Unpack { .. })), "{error}");
    assert_eq!(store_entries(&remote.store()), Vec::<String>::new());
}

#[tokio::test]
async fn rejects_an_archive_that_unpacks_to_another_tree_than_the_lockfile_records() {
    let mut remote = Remote::start().await;
    let (url, sha256, _) = remote.add_archive("tool.tar.gz", release_archive("tool")).await;
    let mut lockfile = locked(&remote, &archive_manifest(&url, &sha256)).await.unwrap();
    let tool = StorePath::from_absolute(RELEASE_STORE_PATH).unwrap();
    lockfile.closures
        .get_mut(SYSTEM)
        .unwrap()
        .get_mut(&tool)
        .unwrap()
        .nar_size += 1;

    let fresh = Store::at(
        remote
            .store()
            .root()
            .with_file_name("fresh"),
    )
    .unwrap();
    let error = installed_into(&remote, &fresh, &lockfile).await.unwrap_err();

    assert!(matches!(error, InstallError::LockedArchiveMismatch { .. }), "{error}");
}

#[tokio::test]
async fn a_changed_archive_is_locked_again() {
    let mut remote = Remote::start().await;
    let (url, sha256, _) = remote.add_archive("tool.tar.gz", release_archive("tool")).await;
    let lockfile = locked(&remote, &archive_manifest(&url, &sha256)).await.unwrap();

    let moved = archive_manifest(&format!("{url}?mirror"), &sha256);
    assert!(!is_up_to_date(&moved, &lockfile, &systems()));
    assert!(!is_up_to_date(&manifest(&["tool@1.2.3"]), &lockfile, &systems()));

    let other_system = ["aarch64-linux".to_string()];
    let error = lock(&moved, Some(&lockfile), &other_system, &remote.remotes(), &remote.store())
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "tool@1.2.3 has no build for aarch64-linux");
}
