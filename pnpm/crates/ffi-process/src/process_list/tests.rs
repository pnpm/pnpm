#![allow(clippy::disallowed_methods, reason = "test setup starts a process the crate does not run")]

use super::{
    creation_time,
    has_children,
    is_child,
    predates,
};
use command_extra::CommandExtra;
use std::process::{
    Command,
    Stdio,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::PROCESSENTRY32W;

fn process(id: u32, parent: u32, image: &str) -> PROCESSENTRY32W {
    let mut entry =
        PROCESSENTRY32W { th32ProcessID: id, th32ParentProcessID: parent, ..Default::default() };
    for (slot, unit) in entry.szExeFile.iter_mut().zip(image.encode_utf16()) {
        *slot = unit;
    }
    entry
}

#[test]
fn a_process_older_than_its_listed_parent_is_not_its_child() {
    let entry = process(8, 4, "node.exe");
    assert!(is_child(&entry, 4, "conhost.exe", |_| false));
    assert!(!is_child(&entry, 4, "conhost.exe", |id| id == 8));
}

#[test]
fn only_a_process_naming_the_parent_and_not_ignored_is_its_child() {
    assert!(!is_child(&process(8, 5, "node.exe"), 4, "conhost.exe", |_| false));
    assert!(!is_child(&process(8, 4, "ConHost.exe"), 4, "conhost.exe", |_| false));
}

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
