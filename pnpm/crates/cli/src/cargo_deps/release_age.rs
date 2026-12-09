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

/// `!crate:<name>` or `crate:!<name>`.
fn is_negated_crate_rule(rule: &str) -> bool {
    rule.strip_prefix('!')
        .is_some_and(|rest| rest.starts_with(CRATE_PREFIX))
        || rule
            .strip_prefix(CRATE_PREFIX)
            .is_some_and(|rest| rest.starts_with('!'))
}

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
        let (Some(minutes), Some(cutoff)) =
            (config.resolved_minimum_release_age(), policy.published_by)
        else {
            return Ok(None);
        };
        let rules = config.minimum_release_age_exclude.iter().flatten();
        if let Some(negated) = rules.clone().find(|rule| is_negated_crate_rule(rule)) {
            return Err(miette::miette!(
                help = "List the crates to exempt, such as crate:<name>",
                "minimumReleaseAgeExclude cannot negate a crate: {negated}",
            ));
        }
        let crate_rules: Vec<&str> = rules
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
    /// oldest of them, as it does for npm packages. Strict mode fails.
    pub(super) fn select(&self, name: &str, releases: Vec<IndexRelease>) -> Result<Selection> {
        let mut oldest_young = None;
        let mut first_undated = None;
        for release in releases {
            match self.maturity(name, &release) {
                Maturity::Mature => return Ok(Selection::unwarned(Some(release))),
                Maturity::Young => oldest_young = Some(release),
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
        if let Some(fallback) = oldest_young {
            if self.strict {
                return Err(miette::miette!(
                    help = "Wait until the release is older, or add crate:{name} to minimumReleaseAgeExclude",
                    "every matching release of crate {name} was published less than {} minutes ago, which minimumReleaseAge forbids",
                    self.minutes,
                ));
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
/// if the caller installs it.
#[derive(Debug)]
pub(super) struct Selection {
    pub(super) release: Option<IndexRelease>,
    warning: Option<String>,
}

impl Selection {
    pub(super) fn unwarned(release: Option<IndexRelease>) -> Self {
        Self { release, warning: None }
    }

    /// The release, after reporting the warning that comes with it.
    pub(super) fn report<Reporter: self::Reporter>(self) -> Option<IndexRelease> {
        if let Some(message) = self.warning {
            Reporter::emit(&LogEvent::Global(GlobalLog { level: LogLevel::Warn, message }));
        }
        self.release
    }
}

#[cfg(test)]
mod tests;
