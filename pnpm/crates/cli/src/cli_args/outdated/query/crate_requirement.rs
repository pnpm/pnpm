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
/// A requirement without a lower bound, such as `<2.0.0` or none at all,
/// starts at `0.0.0`. `None` when the requirement does not parse.
pub(super) fn minimum_of_crate_requirement(requirement: &str) -> Option<node_semver::Version> {
    let requirement = requirement.trim();
    let minimum = match Version::parse(requirement) {
        Ok(version) => version,
        Err(_) if requirement.is_empty() => Version::new(0, 0, 0),
        Err(_) => VersionReq::parse(requirement)
            .ok()?
            .comparators
            .iter()
            .filter_map(lower_bound)
            .max()
            .unwrap_or(Version::new(0, 0, 0)),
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
        // The next prerelease above the bound comes before the next patch.
        Op::Greater if !comparator.pre.is_empty() => Some(Version {
            pre: semver::Prerelease::new(&format!("{}.0", comparator.pre)).ok()?,
            ..Version::new(comparator.major, minor, patch)
        }),
        Op::Greater => Some(match (comparator.minor, comparator.patch) {
            (Some(minor), Some(patch)) => {
                Version::new(comparator.major, minor, patch.saturating_add(1))
            }
            (Some(minor), None) => Version::new(comparator.major, minor.saturating_add(1), 0),
            _ => Version::new(comparator.major.saturating_add(1), 0, 0),
        }),
        _ => Some(at(comparator.major, minor, patch)),
    }
}

#[cfg(test)]
mod tests;
