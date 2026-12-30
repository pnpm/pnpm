use super::is_valid_args_byte;

/// A variable a shebang sets for its interpreter, such as the
/// `NODE_ENV=production` of `#!/usr/bin/env -S NODE_ENV=production node`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvAssignment {
    pub name: String,
    pub value: String,
}

/// What `env -S` replaces or removes. A word that holds one of these does not
/// spell the value the variable gets.
const SPLIT_STRING_SYNTAX: [char; 4] = ['\'', '"', '\\', '$'];

/// What a value may hold besides the characters of interpreter arguments, which
/// a shim does not quote.
const QUOTABLE_VALUE_BYTES: &[u8] = b"*?[]{}()&;%@~";

impl EnvAssignment {
    fn parse(word: &str) -> Option<Self> {
        let (name, value) = word.split_once('=')?;
        let is_literal = !word.contains(SPLIT_STRING_SYNTAX);
        (is_literal && !name.is_empty() && !name.starts_with('-')).then(|| Self {
            name: name.to_string(),
            value: value.to_string(),
        })
    }

    /// Whether the value goes after the one the caller passes, as in
    /// `NODE_OPTIONS`, where pnpm passes module loaders and the `nodeOptions`
    /// setting. `env` itself replaces the value.
    #[must_use]
    pub fn extends_callers_value(&self) -> bool {
        self.name == "NODE_OPTIONS"
    }

    /// Whether the name is an identifier, and every shim can quote the value. A
    /// `!` or `^` changes meaning inside the quotes of a `.cmd` shim.
    pub(super) fn is_shell_safe(&self) -> bool {
        let is_identifier = !self.name.is_empty()
            && !self.name.starts_with(|first: char| first.is_ascii_digit())
            && self.name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
        is_identifier
            && self.value
                .bytes()
                .all(|byte| is_valid_args_byte(byte) || QUOTABLE_VALUE_BYTES.contains(&byte))
    }
}

/// Strip a leading `/usr/bin/env` from the shebang body, with the `-S` and
/// the assignments that may follow it. Returns the assignments and the
/// remainder, which starts at the interpreter.
pub(super) fn strip_env_prefix(body: &str) -> (Vec<EnvAssignment>, &str) {
    let mut assignments = Vec::new();
    let Some(mut rest) = env_command(body) else {
        return (assignments, body);
    };
    loop {
        let (word, after_word) = split_first_word(rest);
        let Some(assignment) = EnvAssignment::parse(word) else {
            return (assignments, rest);
        };
        assignments.push(assignment);
        rest = after_word.trim_start();
    }
}

fn env_command(body: &str) -> Option<&str> {
    let rest = body.strip_prefix("/usr/bin/env")?;
    if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
        return None;
    }
    let rest = rest.trim_start();
    Some(
        rest.strip_prefix("-S")
            .unwrap_or(rest)
            .trim_start(),
    )
}

/// `text` split at its first blank, which stays in the second half.
pub(super) fn split_first_word(text: &str) -> (&str, &str) {
    text.split_at(
        text.find([' ', '\t'])
            .unwrap_or(text.len()),
    )
}
