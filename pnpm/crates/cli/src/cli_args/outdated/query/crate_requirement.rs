//! The lowest release a `crate:` tool's Cargo requirement accepts.

use semver::{
    Comparator,
    Op,
    Version,
    VersionReq,
};

/// The lowest version `requirement` accepts, by Cargo's rules: a complete
/// bare version is exact, as for `cargo install`, a bare partial version is
/// a caret requirement, and comma-separated comparators all have to hold.
/// `None` when the requirement does not parse or bounds nothing from below.
pub(super) fn minimum_of_crate_requirement(requirement: &str) -> Option<node_semver::Version> {
    let minimum = match Version::parse(requirement.trim()) {
        Ok(version) => version,
        Err(_) => VersionReq::parse(requirement)
            .ok()?
            .comparators
            .iter()
            .filter_map(lower_bound)
            .max()?,
    };
    minimum.to_string().parse().ok()
}

fn lower_bound(comparator: &Comparator) -> Option<Version> {
    let minor = comparator.minor.unwrap_or(0);
    let patch = comparator.patch.unwrap_or(0);
    let at = |major, minor, patch| Version {
        pre: comparator.pre.clone(),
        ..Version::new(major, minor, patch)
    };
    match comparator.op {
        Op::Less | Op::LessEq => None,
        Op::Greater => Some(match (comparator.minor, comparator.patch) {
            (Some(minor), Some(patch)) => Version::new(comparator.major, minor, patch + 1),
            (Some(minor), None) => Version::new(comparator.major, minor + 1, 0),
            _ => Version::new(comparator.major + 1, 0, 0),
        }),
        _ => Some(at(comparator.major, minor, patch)),
    }
}

#[cfg(test)]
mod tests;
