/// Quote `value` as one argument of a command printed for the user to run:
/// double quotes on Windows, single quotes elsewhere.
pub(crate) fn shell_quote(value: &str) -> String {
    if cfg!(windows) {
        format!(r#""{}""#, value.replace('"', r#"\""#))
    } else {
        format!("'{}'", value.replace('\'', r"'\''"))
    }
}
