use super::{
    super::{
        Host,
        PackError,
    },
    api,
    fixture,
    tarball_entry_names,
    touch,
};
use crate::{
    output::OutputName,
    pack_output_path,
};
use pnpm_reporter::SilentReporter;
use serde_json::json;
use tempfile::tempdir;

#[test]
fn repacking_excludes_only_the_output_archive() {
    for out in [None, Some("artifacts/%s-%v.tgz")] {
        let (dir, mut opts) = fixture(&json!({ "name": "pkg", "version": "1.2.3" }));
        opts.output.out = out.map(str::to_owned);
        touch(dir.path(), "fixtures/pkg-1.2.3.tgz", "fixture");
        let first = api::<SilentReporter, Host>(&opts).unwrap();
        let archive = dir.path().join(&first.tarball_path);
        let entries = tarball_entry_names(&archive);
        dbg!(&entries);
        assert!(
            entries
                .iter()
                .any(|entry| entry == "package/fixtures/pkg-1.2.3.tgz"),
        );

        for dry_run in [true, false] {
            opts.output.dry_run = dry_run;
            let repeated = api::<SilentReporter, Host>(&opts).unwrap();
            assert_eq!(repeated.contents, first.contents);
            assert_eq!(repeated.unpacked_size, first.unpacked_size);
        }
        assert_eq!(tarball_entry_names(&archive), entries);
    }
}

#[test]
fn pack_output_uses_the_filesystem_case_rules() {
    let (dir, mut opts) = fixture(&json!({
        "name": "pkg", "version": "1.2.3", "files": ["archive.tgz"]
    }));
    touch(dir.path(), "archive.tgz", "existing archive");
    let same_entry = dir.path().join("ARCHIVE.tgz").exists();
    opts.output.out = Some("ARCHIVE.tgz".to_owned());
    for dry_run in [true, false] {
        opts.output.dry_run = dry_run;
        let packed = api::<SilentReporter, Host>(&opts).unwrap();
        dbg!(dry_run, same_entry, &packed.contents);
        assert_eq!(
            packed.contents
                .iter()
                .any(|name| name == "archive.tgz"),
            !same_entry,
        );
    }
}

#[test]
fn output_name_matches_across_case_and_normalization() {
    let matches = |left: &str, right: &str| OutputName::new(left.as_ref()).matches(right.as_ref());
    assert!(matches("café.tgz", "cafe\u{301}.tgz"));
    assert!(matches("CAFÉ.tgz", "cafe\u{301}.tgz"));
    assert!(!matches("café.tgz", "cafe.tgz"));
    assert!(matches("ΣΑΣ.tgz", "σασ.tgz"));
    assert!(matches("ß.tgz", "ẞ.tgz"));
}

#[test]
fn repacking_excludes_hard_links_to_the_output_under_another_case() {
    let (dir, mut opts) = fixture(&json!({
        "name": "pkg", "version": "1.2.3", "files": ["archive.tgz", "ARCHIVE.tgz"]
    }));
    touch(dir.path(), "archive.tgz", "existing archive");
    match std::fs::hard_link(dir.path().join("archive.tgz"), dir.path().join("ARCHIVE.tgz")) {
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        linked => linked.unwrap(),
    }
    opts.output.out = Some("archive.tgz".to_owned());
    for dry_run in [true, false] {
        opts.output.dry_run = dry_run;
        let packed = api::<SilentReporter, Host>(&opts).unwrap();
        dbg!(dry_run, &packed.contents);
        assert!(
            !packed.contents
                .iter()
                .any(|name| name.eq_ignore_ascii_case("archive.tgz")),
        );
    }
}

#[test]
fn pack_output_uses_the_filesystem_normalization_rules() {
    let composed = "café.tgz";
    let decomposed = "cafe\u{301}.tgz";
    for out in [decomposed, "CAFÉ.tgz"] {
        let (dir, mut opts) = fixture(&json!({
            "name": "pkg", "version": "1.2.3", "files": [composed, decomposed]
        }));
        touch(dir.path(), composed, "existing archive");
        touch(dir.path(), decomposed, "sibling archive");
        let (entries, kept) = output_siblings(dir.path(), &[composed, decomposed], out);
        opts.output.out = Some(out.to_owned());
        for dry_run in [true, false] {
            opts.output.dry_run = dry_run;
            let packed = api::<SilentReporter, Host>(&opts).unwrap();
            dbg!(out, dry_run, &kept, &packed.contents);
            let packed_entries: Vec<_> = entries
                .iter()
                .filter(|name| packed.contents.contains(&(**name).to_owned()))
                .collect();
            assert_eq!(packed_entries, kept.iter().collect::<Vec<_>>());
        }
    }
}

/// The names that are their own directory entry, and those a pack to `out`
/// keeps: every entry except the one that is the output file.
fn output_siblings<'name>(
    dir: &std::path::Path,
    names: &[&'name str],
    out: &str,
) -> (Vec<&'name str>, Vec<&'name str>) {
    let dir_entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(Result::unwrap)
        .map(|entry| entry.file_name())
        .collect();
    let entries: Vec<_> = names
        .iter()
        .copied()
        .filter(|name| {
            dir_entries
                .iter()
                .any(|entry| entry == *name)
        })
        .collect();
    let kept = entries
        .iter()
        .copied()
        .filter(|name| !same_file::is_same_file(dir.join(name), dir.join(out)).unwrap_or(false))
        .collect();
    (entries, kept)
}

#[cfg(unix)]
#[test]
fn output_aliases_are_found_without_reading_the_archive() {
    use crate::output::output_aliases;
    use std::os::unix::fs::PermissionsExt;
    let dir = tempdir().unwrap();
    let dest = dir.path().join("archive.tgz");
    let sibling = dir.path().join("sibling.tgz");
    let alias = dir.path().join("alias.tgz");
    let second_alias = dir.path().join("second-alias.tgz");
    std::fs::write(&dest, "existing archive").unwrap();
    std::fs::write(&sibling, "sibling archive").unwrap();
    std::fs::hard_link(&dest, &alias).unwrap();
    std::fs::hard_link(&dest, &second_alias).unwrap();
    std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o000)).unwrap();
    let found = output_aliases(vec![alias.clone(), sibling, second_alias.clone()], &dest);
    std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(found.unwrap(), vec![alias, second_alias]);
}

#[cfg(unix)]
#[test]
fn pack_writes_to_an_output_directory_without_read_permission() {
    use std::os::unix::fs::PermissionsExt;

    let outer = tempdir().unwrap();
    let out_dir = outer.path().join("out");
    std::fs::create_dir(&out_dir).unwrap();
    std::fs::set_permissions(&out_dir, std::fs::Permissions::from_mode(0o300)).unwrap();
    let (_dir, mut opts) = fixture(&json!({ "name": "pkg", "version": "1.2.3" }));
    opts.output.out = Some(
        out_dir
            .join("archive.tgz")
            .to_string_lossy()
            .into_owned(),
    );

    let first = api::<SilentReporter, Host>(&opts);
    let repeated = first
        .as_ref()
        .ok()
        .map(|_| {
            let mut results = Vec::new();
            for dry_run in [true, false] {
                opts.output.dry_run = dry_run;
                results.push(api::<SilentReporter, Host>(&opts));
            }
            results
        });
    let _ = std::fs::set_permissions(&out_dir, std::fs::Permissions::from_mode(0o755));
    let first = first.unwrap();
    assert_eq!(
        first.tarball_path,
        out_dir
            .join("archive.tgz")
            .display()
            .to_string(),
    );
    for result in repeated.unwrap() {
        let result = result.unwrap();
        assert_eq!(result.contents, first.contents);
        assert_eq!(result.unpacked_size, first.unpacked_size);
    }
}

#[cfg(unix)]
#[test]
fn pack_replaces_the_output_symlink_and_keeps_its_target() {
    let (dir, mut opts) = fixture(&json!({ "name": "pkg", "version": "1.2.3" }));
    touch(dir.path(), "fixture.tgz", "fixture");
    let archive = dir.path().join("archive.tgz");
    std::os::unix::fs::symlink("fixture.tgz", &archive).unwrap();
    opts.output.out = Some("archive.tgz".to_owned());
    let packed = api::<SilentReporter, Host>(&opts).unwrap();
    dbg!(&packed.contents);
    assert!(
        packed.contents
            .iter()
            .any(|name| name == "fixture.tgz"),
    );
    assert!(!archive.is_symlink());
    assert_eq!(std::fs::read(dir.path().join("fixture.tgz")).unwrap(), b"fixture");
}

#[test]
fn base_dir_containing_placeholders_is_not_substituted_by_out_template() {
    let outer = tempdir().unwrap();
    let base_dir = outer.path().join("dir-%s-%v-ws");
    let pkg_dir = base_dir.join("packages").join("pkg-a");
    std::fs::create_dir_all(&pkg_dir).unwrap();
    std::fs::write(
        pkg_dir.join("package.json"),
        serde_json::to_string(&json!({ "name": "pkg-a", "version": "1.2.3" })).unwrap(),
    )
    .unwrap();

    let (_unused_dir, mut opts) = fixture(&json!({ "name": "pkg-a", "version": "1.2.3" }));
    opts.dir = pkg_dir;
    opts.output.base_dir = Some(base_dir.clone());
    opts.output.out = Some("sub/%s-%v.tgz".to_string());

    let result = api::<SilentReporter, Host>(&opts).unwrap();
    let expected = base_dir.join("sub").join("pkg-a-1.2.3.tgz");
    assert!(expected.is_file(), "tarball must be written under literal base_dir");
    assert_eq!(result.tarball_path, expected.display().to_string());
    assert!(
        !outer
            .path()
            .join("dir-pkg-a-1.2.3-ws")
            .exists(),
        "parent path placeholders must not be expanded",
    );
}

#[test]
fn pack_output_path_preserves_placeholders_in_base_dir() {
    let outer = tempdir().unwrap();
    let base_dir = pnpm_fs::resolve_path_with_symlinks(outer.path()).unwrap().join("dir-%s-%v-ws");
    let resolved = pack_output_path(&base_dir, Some("%s-%v.tgz"), None, "@scope/pkg", "2.0.0+b1")
        .expect("resolve output path");
    assert_eq!(resolved, base_dir.join("scope-pkg-2.0.0.tgz"));
}

#[test]
fn rejects_dot_and_dotdot_and_metadata_only_versions() {
    for bad_version in
        [".", "..", "+build", "C:", "C:1.0.0", "1.0.0/../../escape", r"1.0.0\..\..\escape"]
    {
        let (_dir, opts) = fixture(&json!({ "name": "pkg", "version": bad_version }));
        let error = api::<SilentReporter, Host>(&opts).unwrap_err();
        assert!(
            matches!(error, PackError::InvalidPackageVersion { .. }),
            "expected InvalidPackageVersion for {bad_version:?}, got {error:?}",
        );
    }
}

#[cfg(unix)]
#[test]
fn destination_with_symlink_and_parent_dir_follows_symlink_target() {
    let outer = tempdir().unwrap();
    let real_parent = outer.path().join("real-parent");
    let real_sub = real_parent.join("sub");
    let pkg_dir = outer.path().join("pkg");
    std::fs::create_dir_all(&real_sub).unwrap();
    std::fs::create_dir_all(&pkg_dir).unwrap();
    std::os::unix::fs::symlink(&real_sub, pkg_dir.join("link")).unwrap();
    std::fs::write(
        pkg_dir.join("package.json"),
        serde_json::to_string(&json!({ "name": "pkg-a", "version": "1.2.3" })).unwrap(),
    )
    .unwrap();

    let (_unused_dir, mut opts) = fixture(&json!({ "name": "pkg-a", "version": "1.2.3" }));
    opts.dir = pkg_dir.clone();
    opts.output.destination = Some("link/../tarballs".to_string());

    api::<SilentReporter, Host>(&opts).unwrap();
    assert!(
        real_parent
            .join("tarballs")
            .join("pkg-a-1.2.3.tgz")
            .is_file(),
        "tarball must be written under the parent of the symlink target",
    );
    assert!(
        !pkg_dir.join("tarballs").exists(),
        "destination must not collapse symlink/.. lexically before filesystem resolution",
    );
}

#[cfg(unix)]
#[test]
fn pack_output_path_resolves_symlink_before_parent_dir() {
    let outer = tempdir().unwrap();
    let real_parent = outer.path().join("real-parent");
    let real_sub = real_parent.join("sub");
    let ws_dir = outer.path().join("ws");
    std::fs::create_dir_all(&real_sub).unwrap();
    std::fs::create_dir_all(&ws_dir).unwrap();
    std::os::unix::fs::symlink(&real_sub, ws_dir.join("link")).unwrap();

    let via_symlink = pack_output_path(&ws_dir, None, Some("link/../tarballs"), "pkg-a", "1.0.0")
        .expect("resolve symlinked output path");
    let direct = pack_output_path(&real_parent, None, Some("tarballs"), "pkg-a", "1.0.0")
        .expect("resolve direct output path");
    assert_eq!(via_symlink, direct);
}

#[cfg(unix)]
#[tokio::test]
async fn pack_output_locks_serialize_symlink_and_direct_paths() {
    use crate::PackOutputLocks;
    use std::sync::{
        Arc,
        atomic::{
            AtomicBool,
            Ordering,
        },
    };

    let outer = tempdir().unwrap();
    let real_parent = outer.path().join("real-parent");
    let ws_dir = outer.path().join("ws");
    std::fs::create_dir_all(real_parent.join("sub")).unwrap();
    std::fs::create_dir_all(&ws_dir).unwrap();
    std::os::unix::fs::symlink(real_parent.join("sub"), ws_dir.join("link")).unwrap();

    let locks = Arc::new(PackOutputLocks::default());
    let first_guard = locks.lock(&real_parent.join("tarballs").join("pkg-a-1.0.0.tgz")).await;
    let second_acquired = Arc::new(AtomicBool::new(false));
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let waiter = {
        let locks = Arc::clone(&locks);
        let second_acquired = Arc::clone(&second_acquired);
        let symlink_path = ws_dir.join("link/../tarballs/pkg-a-1.0.0.tgz");
        tokio::spawn(async move {
            let _ = started_tx.send(());
            let _guard = locks.lock(&symlink_path).await;
            second_acquired.store(true, Ordering::SeqCst);
        })
    };

    started_rx.await.unwrap();
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert!(
        !second_acquired.load(Ordering::SeqCst),
        "second lock on equivalent symlink/../ path must wait while first guard is held",
    );

    drop(first_guard);
    waiter.await.unwrap();
    assert!(second_acquired.load(Ordering::SeqCst));
}
