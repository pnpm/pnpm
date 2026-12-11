//! The `minimumReleaseAge` policy for a crate release pnpm resolves.
//!
//! A sparse-index entry dates each release with its `pubtime`, so the
//! check needs no request beyond the index.

use jiff::Timestamp;
use miette::Result;
use pnpm_cargo_resolver::IndexRelease;
use pnpm_config::{
    Config,
    version_policy::{
        PackageVersionPolicy,
        create_package_version_policy,
    },
};
use pnpm_package_manager::PickPolicy;
use pnpm_reporter::{
    GlobalLog,
    LogEvent,
    LogLevel,
    Reporter,
};

/// The prefix that scopes a `minimumReleaseAgeExclude` rule to crates.
/// A rule without it applies to npm packages only.
const CRATE_PREFIX: &str = "crate:";

/// The `minimumReleaseAge` settings of a [`Config`] that has the check on.
pub(super) struct ReleaseAgePolicy {
    minutes: u64,
    cutoff: Timestamp,
    exclude: Option<PackageVersionPolicy>,
    strict: bool,
    ignore_missing_time: bool,
}

/// How a release measures against a [`ReleaseAgePolicy`].
enum Maturity {
    Mature,
    Young,
    Undated,
}

impl ReleaseAgePolicy {
    /// `None` when `minimumReleaseAge` is off.
    pub(super) fn from_config(config: &Config) -> Result<Option<Self>> {
        let policy = PickPolicy::from_config(config).map_err(miette::Report::new)?;
        let Some(minutes) = config.resolved_minimum_release_age() else {
            return Ok(None);
        };
        // An age reaching past the earliest instant rejects every dated
        // release rather than turning the check off.
        let cutoff = policy.published_by.unwrap_or(Timestamp::MIN);
        let crate_rules: Vec<&str> = config.minimum_release_age_exclude
            .iter()
            .flatten()
            .filter_map(|rule| rule.strip_prefix(CRATE_PREFIX))
            .collect();
        let exclude = if crate_rules.is_empty() {
            None
        } else {
            Some(create_package_version_policy(crate_rules).map_err(miette::Report::new)?)
        };
        Ok(Some(Self {
            minutes,
            cutoff,
            exclude,
            strict: config.resolved_minimum_release_age_strict(),
            ignore_missing_time: config.minimum_release_age_ignore_missing_time,
        }))
    }

    /// The newest of `releases`, given newest first, that is old enough or
    /// that `minimumReleaseAgeExclude` lists as `crate:<name>`. `None` when
    /// `releases` is empty.
    ///
    /// When every dated release is too new, non-strict mode takes the
    /// lowest version among them. Strict mode fails.
    pub(super) fn select(&self, name: &str, releases: Vec<IndexRelease>) -> Result<Selection> {
        let mut lowest_young = None;
        let mut first_undated = None;
        for release in releases {
            match self.maturity(name, &release) {
                Maturity::Mature => return Ok(Selection::unwarned(Some(release))),
                Maturity::Young => lowest_young = Some(release),
                Maturity::Undated if self.ignore_missing_time => {
                    let warning = format!(
                        "The Cargo index does not record when crate {name} {} was published; skipping the minimumReleaseAge check for it",
                        release.version,
                    );
                    return Ok(Selection { release: Some(release), warning: Some(warning) });
                }
                Maturity::Undated => {
                    first_undated.get_or_insert(release);
                }
            }
        }
        if let Some(fallback) = lowest_young {
            if self.strict {
                return Err(self.every_release_too_young(name));
            }
            let warning = format!(
                "Every matching release of crate {name} was published less than {} minutes ago (minimumReleaseAge); using {}",
                self.minutes, fallback.version,
            );
            return Ok(Selection { release: Some(fallback), warning: Some(warning) });
        }
        match first_undated {
            Some(undated) => Err(miette::miette!(
                help = "Set minimumReleaseAgeIgnoreMissingTime to true to install releases the index does not date",
                "the Cargo index does not record when crate {name} {} was published, so pnpm cannot apply minimumReleaseAge",
                undated.version,
            )),
            None => Ok(Selection::unwarned(None)),
        }
    }

    /// The error strict mode raises when every matching release of crate
    /// `name` is too new.
    fn every_release_too_young(&self, name: &str) -> miette::Report {
        miette::miette!(
            help = format!(
                "Wait until the release is older, or add crate:{name} to minimumReleaseAgeExclude"
            ),
            "every matching release of crate {name} was published less than {} minutes ago, which minimumReleaseAge forbids",
            self.minutes,
        )
    }

    /// The installed `release` that an update keeps while the policy holds
    /// back every newer release, with the warning its age calls for.
    pub(super) fn keep(&self, name: &str, release: IndexRelease) -> Selection {
        let warning = match self.maturity(name, &release) {
            Maturity::Mature => None,
            Maturity::Young => Some(format!(
                "Crate {name} {} was published less than {} minutes ago (minimumReleaseAge); keeping the installed release",
                release.version, self.minutes,
            )),
            Maturity::Undated => Some(format!(
                "The Cargo index does not record when crate {name} {} was published; keeping the installed release",
                release.version,
            )),
        };
        Selection { release: Some(release), warning }
    }

    fn maturity(&self, name: &str, release: &IndexRelease) -> Maturity {
        let excluded = self.exclude
            .as_ref()
            .is_some_and(|exclude| exclude.matches_version(name, &release.version.to_string()));
        match release.pubtime {
            _ if excluded => Maturity::Mature,
            Some(pubtime) if pubtime <= self.cutoff => Maturity::Mature,
            Some(_) => Maturity::Young,
            None => Maturity::Undated,
        }
    }
}

/// The release a [`ReleaseAgePolicy`] picks, with the warning to report
/// if pnpm installs it.
#[derive(Debug)]
pub(crate) struct Selection<Release = Option<IndexRelease>> {
    pub(crate) release: Release,
    warning: Option<String>,
}

impl<Release> Selection<Release> {
    pub(super) fn unwarned(release: Release) -> Self {
        Self { release, warning: None }
    }

    /// The release, after reporting the warning that comes with it.
    pub(crate) fn report<Reporter: self::Reporter>(self) -> Release {
        if let Some(message) = self.warning {
            Reporter::emit(&LogEvent::Global(GlobalLog { level: LogLevel::Warn, message }));
        }
        self.release
    }

    pub(super) fn try_map<Mapped>(
        self,
        map: impl FnOnce(Release) -> Result<Mapped>,
    ) -> Result<Selection<Mapped>> {
        Ok(Selection { release: map(self.release)?, warning: self.warning })
    }
}

#[cfg(test)]
mod tests;
