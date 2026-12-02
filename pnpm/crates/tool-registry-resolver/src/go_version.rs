//! Versions and version constraints as the tool registry compares them.
//!
//! The registry's `semver("...")` is not npm's semver. It follows
//! [hashicorp/go-version](https://github.com/hashicorp/go-version): a version
//! has any number of numeric segments, and a comparison other than `=` and
//! `!=` never matches a prerelease unless the constraint names one.

use std::cmp::Ordering;

/// A version in the form the registry's constraints compare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoVersion {
    segments: Vec<u64>,
    prerelease: String,
}

impl GoVersion {
    /// `None` when `text` is not a version, such as a tag that is a date.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.strip_prefix('v').unwrap_or(text);
        // Build metadata is checked, then left out of every comparison.
        let (text, metadata) = text
            .split_once('+')
            .unwrap_or((text, "x"));
        let is_metadata = |part: &str| !part.is_empty() && part.chars().all(is_metadata_character);
        if !metadata.split('.').all(is_metadata) {
            return None;
        }
        let numeric_end = text
            .find(|character: char| !character.is_ascii_digit() && character != '.')
            .unwrap_or(text.len());
        let (numbers, rest) = text.split_at(numeric_end);
        let mut segments = numbers
            .split('.')
            .map(str::parse::<u64>)
            .map(Result::ok)
            .collect::<Option<Vec<_>>>()?;
        let prerelease = rest.strip_prefix('-').unwrap_or(rest);
        let is_valid = prerelease.chars().all(is_prerelease_character);
        if !is_valid || rest == "-" || prerelease.starts_with('.') {
            return None;
        }
        while segments.len() < 3 {
            segments.push(0);
        }
        Some(Self { segments, prerelease: prerelease.to_string() })
    }

    /// The numeric segment at `index`: 0 is the major version.
    #[must_use]
    pub fn segment(&self, index: usize) -> u64 {
        self.segments
            .get(index)
            .copied()
            .unwrap_or(0)
    }

    fn has_prerelease(&self) -> bool {
        !self.prerelease.is_empty()
    }

    fn has_equal_segments(&self, other: &Self) -> bool {
        compare_segments(&self.segments, &other.segments) == Ordering::Equal
    }
}

impl GoVersion {
    /// How go-version orders two versions. It is not an `Ord`: go-version
    /// ranks a missing prerelease part above a word and below a number,
    /// which is not transitive, and two versions that differ only in
    /// trailing zero segments compare as equal.
    fn compare(&self, other: &Self) -> Ordering {
        compare_segments(&self.segments, &other.segments)
            .then_with(|| compare_prereleases(&self.prerelease, &other.prerelease))
    }
}

fn is_metadata_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '-' | '~')
}

fn is_prerelease_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '-' | '~' | '.')
}

fn compare_segments(left: &[u64], right: &[u64]) -> Ordering {
    let length = left.len().max(right.len());
    (0..length)
        .map(|index| {
            let left = left.get(index).copied().unwrap_or(0);
            left.cmp(&right.get(index).copied().unwrap_or(0))
        })
        .find(|ordering| *ordering != Ordering::Equal)
        .unwrap_or(Ordering::Equal)
}

/// A version without a prerelease is newer than the same version with one.
fn compare_prereleases(left: &str, right: &str) -> Ordering {
    match (left.is_empty(), right.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        (false, false) => {}
    }
    let mut left_parts = left.split('.');
    let mut right_parts = right.split('.');
    loop {
        let ordering = match (left_parts.next(), right_parts.next()) {
            (None, None) => return Ordering::Equal,
            (left, right) => compare_prerelease_parts(left.unwrap_or(""), right.unwrap_or("")),
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
}

/// A numeric part is older than a word, and a missing part is older than a
/// number and newer than a word.
fn compare_prerelease_parts(left: &str, right: &str) -> Ordering {
    if left == right {
        return Ordering::Equal;
    }
    let left_number = left.parse::<u64>().ok();
    let right_number = right.parse::<u64>().ok();
    if left.is_empty() {
        return if right_number.is_some() { Ordering::Less } else { Ordering::Greater };
    }
    if right.is_empty() {
        return if left_number.is_some() { Ordering::Greater } else { Ordering::Less };
    }
    match (left_number, right_number) {
        (Some(left), Some(right)) => left.cmp(&right),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => left.cmp(right),
    }
}

/// Why a constraint could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConstraintError {
    /// An operator the registry does not use, such as `~>`.
    UnknownOperator(String),
    /// The text after the operator is not a version.
    InvalidVersion(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Operator {
    Equal,
    NotEqual,
    Greater,
    GreaterOrEqual,
    Less,
    LessOrEqual,
}

/// The comma-separated parts of a constraint. A version satisfies it when
/// it satisfies every part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Constraint(Vec<(Operator, GoVersion)>);

impl Constraint {
    pub fn parse(text: &str) -> Result<Self, ConstraintError> {
        text.split(',')
            .map(str::trim)
            .map(parse_part)
            .collect::<Result<_, _>>()
            .map(Self)
    }

    #[must_use]
    pub fn admits(&self, version: &GoVersion) -> bool {
        self.0.iter().all(|(operator, wanted)| check(version, *operator, wanted))
    }
}

fn parse_part(part: &str) -> Result<(Operator, GoVersion), ConstraintError> {
    let operator_end =
        part.find(|character: char| character.is_ascii_alphanumeric()).unwrap_or(part.len());
    let (operator, version) = part.split_at(operator_end);
    let operator = match operator.trim() {
        "" | "=" => Operator::Equal,
        "!=" => Operator::NotEqual,
        ">" => Operator::Greater,
        ">=" => Operator::GreaterOrEqual,
        "<" => Operator::Less,
        "<=" => Operator::LessOrEqual,
        other => return Err(ConstraintError::UnknownOperator(other.to_string())),
    };
    let version = GoVersion::parse(version.trim())
        .ok_or_else(|| ConstraintError::InvalidVersion(version.trim().to_string()))?;
    Ok((operator, version))
}

fn check(version: &GoVersion, operator: Operator, wanted: &GoVersion) -> bool {
    let ordering = version.compare(wanted);
    match operator {
        Operator::Equal => ordering == Ordering::Equal,
        Operator::NotEqual => ordering != Ordering::Equal,
        Operator::Greater => allows_prerelease(version, wanted) && ordering == Ordering::Greater,
        Operator::GreaterOrEqual => {
            allows_prerelease(version, wanted) && ordering != Ordering::Less
        }
        Operator::Less => allows_prerelease(version, wanted) && ordering == Ordering::Less,
        Operator::LessOrEqual => {
            allows_prerelease(version, wanted) && ordering != Ordering::Greater
        }
    }
}

/// An ordering comparison matches a prerelease only against a constraint
/// that names a prerelease of the same version.
fn allows_prerelease(version: &GoVersion, wanted: &GoVersion) -> bool {
    match (version.has_prerelease(), wanted.has_prerelease()) {
        (true, true) => version.has_equal_segments(wanted),
        (true, false) => false,
        (false, _) => true,
    }
}

#[cfg(test)]
mod tests;
