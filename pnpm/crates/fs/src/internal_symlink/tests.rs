use super::{
    CanonicalTargetRoots,
    admit_internal_symlink_with_roots,
    admit_internal_symlink_within,
};
use std::{
    fs,
    os::unix::fs::symlink,
};

#[test]
fn admit_internal_symlink_with_roots_accepts_extra_root_and_rejects_outside() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("pkg");
    let extra = dir.path().join("extra");
    let outside = dir.path().join("outside");
    fs::create_dir_all(pkg.join("node_modules")).unwrap();
    fs::create_dir_all(extra.join("dep")).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(extra.join("dep/index.js"), "ok").unwrap();
    fs::write(outside.join("secret.txt"), "no").unwrap();

    symlink(extra.join("dep"), pkg.join("node_modules/in_extra")).unwrap();
    symlink("../node_modules/in_extra", pkg.join("node_modules/hop")).unwrap();
    symlink(&outside, pkg.join("node_modules/in_outside")).unwrap();
    symlink("../node_modules/in_outside", pkg.join("node_modules/bad_hop")).unwrap();

    let primary = fs::canonicalize(&pkg).ok();
    let extra_canon = CanonicalTargetRoots::canonicalize_paths(&[extra.as_path()]);
    let roots = CanonicalTargetRoots { primary: primary.as_deref(), extra: &extra_canon };

    assert!(
        admit_internal_symlink_with_roots(&pkg, &pkg.join("node_modules/hop"), roots)
            .unwrap()
            .is_ok(),
    );
    assert!(
        admit_internal_symlink_within(&pkg, &pkg.join("node_modules/hop"), &[]).unwrap().is_err(),
    );
    assert!(
        admit_internal_symlink_with_roots(&pkg, &pkg.join("node_modules/bad_hop"), roots)
            .unwrap()
            .is_err(),
    );
}
