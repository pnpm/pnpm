/// Wrap `value` in PowerShell single quotes, doubling every quote character,
/// so PowerShell treats it as a literal with no expansion. PowerShell also
/// treats typographic apostrophes as string delimiters.
#[must_use]
pub fn pwsh_quote(value: &str) -> String {
    let mut quoted = String::from('\'');
    for character in value.chars() {
        quoted.push(character);
        if matches!(character, '\'' | '‘'..='‛') {
            quoted.push(character);
        }
    }
    quoted.push('\'');
    quoted
}

/// Backtick-escape `value` for literal use inside a PowerShell double-quoted
/// string, so `$`, backticks, and quote characters do not expand or end the
/// string. PowerShell also treats typographic double quotes as string
/// delimiters.
#[must_use]
pub(crate) fn pwsh_escape_double_quoted(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        if matches!(character, '`' | '$' | '"' | '“'..='„') {
            escaped.push('`');
        }
        escaped.push(character);
    }
    escaped
}
