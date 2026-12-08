use super::{
    RemovedCommandError,
    reject_removed_command,
};

fn command_line(args: &[&str]) -> Vec<String> {
    args.iter()
        .map(ToString::to_string)
        .collect()
}

#[test]
fn env_is_rejected_with_or_without_arguments() {
    for args in [&["env"][..], &["env", "use", "--global", "22"], &["env", "list"]] {
        assert!(
            matches!(reject_removed_command(&command_line(args)), Err(RemovedCommandError::Env)),
            "{args:?}",
        );
    }
}

#[test]
fn other_commands_fall_through() {
    assert!(reject_removed_command(&command_line(&["build"])).is_ok());
    assert!(reject_removed_command(&command_line(&["environment"])).is_ok());
    assert!(reject_removed_command(&[]).is_ok());
}
