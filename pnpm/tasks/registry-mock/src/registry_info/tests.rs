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
