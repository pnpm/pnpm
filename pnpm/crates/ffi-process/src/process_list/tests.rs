#![allow(clippy::disallowed_methods, reason = "test setup starts a process the crate does not run")]

use super::{
    creation_time,
    has_children,
    predates,
};
use command_extra::CommandExtra;
use std::process::{
    Command,
    Stdio,
};

#[test]
fn a_process_older_than_the_parent_is_an_earlier_holders_child() {
    assert!(predates(Some(1), Some(2)));
    assert!(!predates(Some(2), Some(2)));
    assert!(!predates(Some(3), Some(2)));
}

#[test]
fn a_process_of_unknown_age_does_not_predate_the_parent() {
    assert!(!predates(None, Some(2)));
    assert!(!predates(Some(1), None));
}

#[test]
fn a_spawned_child_is_counted() {
    let mut child = Command::new("cmd")
        .with_args(["/d", "/c", "set /p answer="])
        .with_stdin(Stdio::piped())
        .with_stdout(Stdio::null())
        .with_stderr(Stdio::null())
        .spawn()
        .expect("spawn cmd");
    let parent_created = creation_time(std::process::id());
    let child_created = creation_time(child.id());
    let counted = has_children(std::process::id(), "conhost.exe");
    child.kill().expect("end the child");
    child.wait().expect("reap the child");

    assert!(parent_created.is_some(), "the parent's creation time is readable");
    assert!(child_created >= parent_created, "the child is not older than its parent");
    assert_eq!(counted, Some(true));
}
