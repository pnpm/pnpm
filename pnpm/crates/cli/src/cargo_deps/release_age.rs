//! The `minimumReleaseAge` policy for a crate release pnpm resolves.
//!
//! A sparse-index entry dates each release with its `pubtime`, so the
//! check needs no request beyond the index.

use jiff::Timestamp;
use miette::{
    IntoDiagnostic,
    Result,
    WrapErr,
};
use pnpm_cargo_resolver::IndexRelease;
use pnpm_config::{
    Config,
    version_policy::{
        PackageVersionPolicy,
        create_package_version_policy,
    },
};
use pnpm_reporter::{
    GlobalLog,
    LogEvent,
    LogLevel,
    Reporter,
};

/// The `minimumReleaseAge` settings of a [`Config`] that has the check on.
pub(super) struct ReleaseAgePolicy {
    minutes: u64,
    cutoff: Timestamp,
    exclude: PackageVersionPolicy,
    strict: bool,
    ignore_missing_time: bool,
}

impl ReleaseAgePolicy {
    /// `None` when `minimumReleaseAge` is off.
    pub(super) fn from_config(config: &Config) -> Result<Option<Self>> {
        let Some(minutes) = config.resolved_minimum_release_age() else {
            return Ok(None);
        };
        let cutoff = pnpm_time::release_cutoff(config.resolved_reference_time(), minutes)
            .ok_or_else(|| miette::miette!("minimumReleaseAge cutoff is out of range"))?;
        let exclude =
            create_package_version_policy(config.minimum_release_age_exclude.iter().flatten())
                .into_diagnostic()
                .wrap_err("compile the minimum-release-age-exclude policy")?;
        Ok(Some(Self {
            minutes,
            cutoff,
            exclude,
            strict: config.resolved_minimum_release_age_strict(),
            ignore_missing_time: config.minimum_release_age_ignore_missing_time,
        }))
    }

    /// The newest of `releases`, given newest first, that is old enough or
    /// that `minimumReleaseAgeExclude` lists. `None` when `releases` is
    /// empty.
    ///
    /// When every release is too new, non-strict mode takes the oldest of
    /// them, as it does for npm packages. Strict mode fails.
    pub(super) fn pick<Reporter: self::Reporter>(
        &self,
        name: &str,
        releases: Vec<IndexRelease>,
    ) -> Result<Option<IndexRelease>> {
        for release in &releases {
            if self.is_mature::<Reporter>(name, release)? {
                return Ok(Some(release.clone()));
            }
        }
        let Some(fallback) = releases.into_iter().last() else {
            return Ok(None);
        };
        if self.strict {
            return Err(miette::miette!(
                help =
                    "Wait until the release is older, or add the crate to minimumReleaseAgeExclude",
                "every matching release of crate {name} was published less than {} minutes ago, which minimumReleaseAge forbids",
                self.minutes,
            ));
        }
        warn::<Reporter>(format!(
            "Every matching release of crate {name} was published less than {} minutes ago (minimumReleaseAge); using {}",
            self.minutes, fallback.version,
        ));
        Ok(Some(fallback))
    }

    fn is_mature<Reporter: self::Reporter>(
        &self,
        name: &str,
        release: &IndexRelease,
    ) -> Result<bool> {
        if self.exclude.matches_version(name, &release.version.to_string()) {
            return Ok(true);
        }
        match release.pubtime {
            Some(pubtime) => Ok(pubtime <= self.cutoff),
            None if self.ignore_missing_time => {
                warn::<Reporter>(format!(
                    "The Cargo index does not record when crate {name} {} was published; skipping the minimumReleaseAge check for it",
                    release.version,
                ));
                Ok(true)
            }
            None => Err(miette::miette!(
                help = "Set minimumReleaseAgeIgnoreMissingTime to true to install releases the index does not date",
                "the Cargo index does not record when crate {name} {} was published, so pnpm cannot apply minimumReleaseAge",
                release.version,
            )),
        }
    }
}

fn warn<Reporter: self::Reporter>(message: String) {
    Reporter::emit(&LogEvent::Global(GlobalLog { level: LogLevel::Warn, message }));
}

#[cfg(test)]
mod tests;
