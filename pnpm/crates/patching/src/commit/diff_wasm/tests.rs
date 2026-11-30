use super::{
    DiffOutputWriter,
    MAX_DIFF_ENTRIES,
    enforce_entry_limit,
};
use crate::commit::PatchCommitError;
use std::{
    fmt,
    path::Path,
};

#[test]
fn diff_output_writer_stops_at_its_limit() {
    let mut output = String::new();
    let mut writer = DiffOutputWriter { output: &mut output, limit: 2 };

    assert!(fmt::write(&mut writer, format_args!("larger than the limit")).is_err());
    assert!(output.len() <= 2);
}

#[test]
fn diff_entry_limit_stops_before_inserting_an_extra_entry() {
    let mut entries = MAX_DIFF_ENTRIES;

    let error = enforce_entry_limit(Path::new("extra"), &mut entries)
        .expect_err("the entry limit should be enforced");

    assert!(matches!(
        error,
        PatchCommitError::UnsupportedFile {
            path,
            reason: "packages with more than 100000 files and directories cannot be patched in WebContainers",
        } if path == "extra"
    ));
}
