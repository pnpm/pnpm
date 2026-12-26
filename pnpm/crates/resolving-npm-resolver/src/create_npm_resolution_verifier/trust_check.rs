use super::{
    NpmResolutionVerifier,
    format_trust_violation,
    policy_snapshot::NEGATED_EXCLUDES_KEY,
};
use crate::{
    TrustCheckOptions,
    trust_checks::fail_if_trust_downgraded,
    violation_codes::TRUST_DOWNGRADE_VIOLATION_CODE,
};
use pnpm_lockfile::PkgName;
use pnpm_resolving_resolver_base::{
    ResolutionVerification,
    TrustPolicy,
};
use serde_json::Value as JsonValue;

impl NpmResolutionVerifier {
    /// Every unconditional binding must have been checked under the same
    /// registry routing maps before a cached verification can be trusted.
    pub(super) fn past_check_has_structural_rules(
        &self,
        cached_policy: &serde_json::Map<String, JsonValue>,
    ) -> bool {
        let recorded_every_unconditional_rule = [
            "tarballUrlBinding",
            "revisionHistoryBinding",
            "integrityRequired",
            "variationResolutionsVerified",
            "partialPublishTimes",
            "versionTimeRequiredWhenStrict",
        ]
        .into_iter()
        .all(|flag| {
            cached_policy
                .get(flag)
                .and_then(JsonValue::as_bool)
                .unwrap_or(false)
        });
        if !recorded_every_unconditional_rule || !self.past_check_read_negation(cached_policy) {
            return false;
        }

        ["namedRegistriesRouting", "registriesRouting", "registryOptions"]
            .into_iter()
            .all(|key| cached_policy.get(key) == self.policy_snapshot.get(key))
    }

    fn past_check_read_negation(&self, cached_policy: &serde_json::Map<String, JsonValue>) -> bool {
        cached_policy.contains_key(NEGATED_EXCLUDES_KEY)
            || !self.release_age.sorted_excludes
                .iter()
                .chain(&self.trust.sorted_excludes)
                .any(|exclude| exclude.starts_with('!'))
    }

    /// Run the resolver-time `failIfTrustDowngraded` check against the
    /// pinned lockfile version.
    pub(super) async fn run_trust_check(
        &self,
        registry: &str,
        name: &PkgName,
        version: &str,
    ) -> Option<ResolutionVerification> {
        let meta = match self.fetch_full_meta_for_trust(registry, name).await {
            Ok(meta) => meta,
            // A transport failure propagates the registry's own fetch error so
            // the install aborts with it rather than folding it into a policy
            // violation.
            Err(message) => return Some(ResolutionVerification::FetchFailed { message }),
        };
        let trust_opts = TrustCheckOptions {
            trust_policy_exclude: self.trust.exclude.as_ref(),
            trust_policy_ignore_after_minutes: self.trust.ignore_after,
            now: self.now,
            ignore_missing_time_field: self.metadata.ignore_missing_time_field,
            warn: Some(self.metadata.http_client.warning_handler()),
        };
        match fail_if_trust_downgraded(meta.as_ref(), version, &trust_opts) {
            Ok(()) => None,
            Err(err) => Some(ResolutionVerification::Err {
                code: TRUST_DOWNGRADE_VIOLATION_CODE,
                reason: format_trust_violation(err),
            }),
        }
    }
}

impl super::TrustCheck {
    pub(super) fn new(opts: super::VerificationTrustOptions) -> Self {
        let sorted_excludes = super::policy_snapshot::sorted_unique(opts.exclude_patterns);
        Self {
            policy: opts.policy,
            exclude: opts.exclude,
            ignore_after: opts.ignore_after,
            sorted_excludes,
        }
    }

    pub(super) fn trust_check_active(&self) -> bool {
        matches!(self.policy, Some(TrustPolicy::NoDowngrade))
    }

    pub(super) fn trust_policy_wire_str(&self) -> Option<&'static str> {
        match self.policy {
            Some(TrustPolicy::NoDowngrade) => Some("no-downgrade"),
            Some(TrustPolicy::Off) | None => None,
        }
    }
}
