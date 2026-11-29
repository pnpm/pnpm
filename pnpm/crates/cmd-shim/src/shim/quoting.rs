//! PowerShell quoting. The `sh` and `cmd` quoting the shims use is in
//! `pnpm-shell-quote`, where Creusot proves it.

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
