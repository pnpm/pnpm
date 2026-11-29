//! The order of nixpkgs versions, which are not semver.

/// Words that mark a version as one that precedes a release.
const PRERELEASE_WORDS: [&str; 9] =
    ["alpha", "beta", "dev", "git", "nightly", "pre", "rc", "snapshot", "unstable"];

/// A version as its runs of digits and of letters. Punctuation separates the
/// runs and does not count, so `5.2-p21` equals `5.2p21`.
///
/// The derived order compares run by run, and a version that is the start of
/// another is the older one: `2.33.1` precedes `2.33.1+1`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Version(Vec<Run>);

/// Letters precede a number, so `1.27rc3` precedes `1.27.1`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Run {
    Letters(String),
    Number(u64),
}

#[derive(PartialEq, Eq)]
enum Class {
    Letter,
    Digit,
    Separator,
}

impl Version {
    pub(crate) fn parse(version: &str) -> Self {
        let runs = version
            .as_bytes()
            .chunk_by(|left, right| class(*left) == class(*right))
            .filter_map(run)
            .collect();
        Self(runs)
    }
}

/// Whether `version` precedes a release: it holds one of
/// [`PRERELEASE_WORDS`], or a stage in Python's form, as `3.15.0a7` and
/// `3.15.0b4` do.
///
/// A letter with no number after it is a patch release, as in OpenSSL's
/// `1.1.1b`. So is a letter that punctuation sets apart, as in the JDK's
/// `8u462-b08`.
pub(crate) fn is_prerelease(version: &str) -> bool {
    let has_word = Version::parse(version).0
        .iter()
        .any(|run| matches!(run, Run::Letters(word) if PRERELEASE_WORDS.contains(&word.as_str())));
    let has_stage = version
        .as_bytes()
        .windows(3)
        .any(|window| {
            matches!(window, [before, b'a' | b'b', after] if before.is_ascii_digit() && after.is_ascii_digit())
        });
    has_word || has_stage
}

fn class(byte: u8) -> Class {
    match byte {
        byte if byte.is_ascii_alphabetic() => Class::Letter,
        byte if byte.is_ascii_digit() => Class::Digit,
        _ => Class::Separator,
    }
}

fn run(bytes: &[u8]) -> Option<Run> {
    let text = std::str::from_utf8(bytes).ok()?;
    match class(*bytes.first()?) {
        Class::Letter => Some(Run::Letters(text.to_ascii_lowercase())),
        // A number too long to hold is the newest there is.
        Class::Digit => Some(Run::Number(text.parse().unwrap_or(u64::MAX))),
        Class::Separator => None,
    }
}

#[cfg(test)]
mod tests;
