use std::time::Duration;

use pnpr_error::RegistryError;

use super::upstream::{
    Interval,
    parse_age,
};

/// When a cached npm tarball is served without refreshing its expired
/// package metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TarballTrust {
    Never,
    /// Once metadata fetched at least this long after the version was
    /// published still lists the version. Zero trusts every cached tarball,
    /// even one without a known publish time.
    After(Duration),
}

impl Default for TarballTrust {
    /// 24 hours, by when most malicious versions have been removed.
    fn default() -> Self {
        Self::After(Duration::from_hours(24))
    }
}

pub(super) fn resolve_tarball_trust(
    name: &str,
    raw: Option<&Interval>,
) -> Result<TarballTrust, RegistryError> {
    let Some(Interval(raw)) = raw else { return Ok(TarballTrust::default()) };
    if raw.trim() == "never" {
        return Ok(TarballTrust::Never);
    }
    parse_age(raw)
        .map(TarballTrust::After)
        .ok_or_else(|| RegistryError::InvalidConfig {
            reason: format!(
                r#"upstream {name:?} has an invalid trustTarballsAfter {raw:?}; use "never" or an age with a unit, such as "24h""#,
            ),
        })
}
