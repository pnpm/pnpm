//! Quoting for a command the user copies into their shell.

/// `value` quoted for the user's shell: double quotes on Windows, single
/// quotes elsewhere.
pub(crate) fn shell_quote(value: &str) -> String {
    if cfg!(windows) {
        format!(r#""{}""#, value.replace('"', r#"\""#))
    } else {
        format!("'{}'", value.replace('\'', r"'\''"))
    }
}
