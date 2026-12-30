#![cfg(unix)]

use command_extra::CommandExtra;
use std::process::Command;

#[test]
fn captures_the_last_write_when_the_child_exits_during_a_select_timeout() {
    // Let the child finish between the timeout and the next status check.
    let script = concat!(
        r#"
import os
import select

real_select = select.select

def timeout_once(readers, *args):
    select.select = real_select
    os.write(readers[0], b"go\n")
    process.wait(timeout=5)
    return [], [], []

select.select = timeout_once
"#,
        include_str!("../fixtures/terminal_prompt.py"),
    );
    let output = Command::new("python3")
        .with_args([
            "-c",
            script,
            "sh",
            "-c",
            "read line && printf 'final diagnostic' >&2 && exit 37",
        ])
        .output()
        .expect("run the terminal prompt fixture");
    assert_eq!(output.status.code(), Some(37), "{output:?}");
    assert!(output.stdout.ends_with(b"final diagnostic"), "{output:?}");
}
