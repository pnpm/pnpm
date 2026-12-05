use super::{
    PreparedRegistryInfo,
    RegistryInfo,
};
use std::fs;

#[test]
fn end_records_continues_past_an_unreadable_record() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let malformed = dir.path().join("malformed.json");
    let valid = dir.path().join("valid.json");
    fs::write(&malformed, "{ not json").expect("write malformed record");
    // No process has this PID, so no signal is sent.
    let record = PreparedRegistryInfo { info: RegistryInfo { port: 4873, pid: u32::MAX } };
    fs::write(&valid, serde_json::to_string(&record).expect("serialize record"))
        .expect("write valid record");

    let (ended, errors) = PreparedRegistryInfo::end_records(&[&malformed, &valid]);

    assert_eq!(ended.map(|prepared| prepared.info), Some(record.info));
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("malformed.json"), "{errors:?}");
    assert!(malformed.exists(), "an unreadable record is kept");
    assert!(!valid.exists(), "an ended record is removed");
}

#[cfg(unix)]
#[test]
fn end_records_continues_past_a_record_it_cannot_remove() {
    use std::os::unix::fs::PermissionsExt;

    let locked_dir = tempfile::tempdir().expect("create temp dir");
    let open_dir = tempfile::tempdir().expect("create temp dir");
    let locked = locked_dir.path().join("locked.json");
    let open = open_dir.path().join("open.json");
    // No process has this PID, so no signal is sent.
    let record = PreparedRegistryInfo { info: RegistryInfo { port: 4873, pid: u32::MAX } };
    let text = serde_json::to_string(&record).expect("serialize record");
    fs::write(&locked, &text).expect("write locked record");
    fs::write(&open, &text).expect("write open record");
    fs::set_permissions(locked_dir.path(), fs::Permissions::from_mode(0o555))
        .expect("make the record's directory read-only");
    if fs::write(locked_dir.path().join("probe"), "").is_ok() {
        // Running as root, which ignores directory permissions.
        return;
    }

    let (ended, errors) = PreparedRegistryInfo::end_records(&[&locked, &open]);

    fs::set_permissions(locked_dir.path(), fs::Permissions::from_mode(0o755))
        .expect("restore the record's directory");
    assert_eq!(ended.map(|prepared| prepared.info), Some(record.info));
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("locked.json"), "{errors:?}");
    assert!(locked.exists(), "a record that cannot be removed stays");
    assert!(!open.exists(), "the next record is still ended");
}
