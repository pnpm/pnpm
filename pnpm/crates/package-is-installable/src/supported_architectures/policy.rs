use super::platform::SupportedPlatform;
use serde::{
    Deserialize,
    Serialize,
};

/// Independent lockfile coverage, required tool variants, and local downloads.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchitecturePolicy {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolve: Option<Vec<SupportedPlatform>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fetch: Option<Vec<SupportedPlatform>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub required: Option<Vec<SupportedPlatform>>,
}

impl ArchitecturePolicy {
    pub(super) fn fetch_targets(&self) -> &[SupportedPlatform] {
        self.fetch
            .as_deref()
            .unwrap_or(&[SupportedPlatform::Current])
    }

    /// [`SupportedPlatform::sorted_names`] of `resolve`.
    #[must_use]
    pub fn resolve_platform_names(&self) -> Option<Vec<String>> {
        self.resolve.as_deref().map(SupportedPlatform::sorted_names)
    }

    /// The host that a fetching operation would need outside its lockfile coverage.
    #[must_use]
    pub fn uncovered_fetch_host(&self) -> Option<String> {
        let resolve = self.resolve.as_deref()?;
        if !self.fetch_targets().contains(&SupportedPlatform::Current)
            || resolve.contains(&SupportedPlatform::Current)
        {
            return None;
        }
        if let Some(host) = SupportedPlatform::expand(&[SupportedPlatform::Current]).pop() {
            return (!covers_host(resolve, &host)).then(|| host.to_string());
        }
        let os = pnpm_detect_libc::host_platform();
        let cpu = pnpm_detect_libc::host_arch();
        let suffix = if os == "linux"
            && pnpm_detect_libc::detect().is_some_and(|libc| libc.as_str() == "musl")
        {
            "-musl"
        } else {
            ""
        };
        let tag = format!("{os}-{cpu}{suffix}");
        let covered = tag
            .parse::<SupportedPlatform>()
            .is_ok_and(|host| match host {
                SupportedPlatform::Named(host) => covers_host(resolve, &host),
                SupportedPlatform::Current => false,
            });
        (!covered).then_some(tag)
    }

    pub(super) fn validate(&self) -> Result<(), String> {
        let covered = self.resolve.as_deref().map(SupportedPlatform::expand);
        for (field, targets) in
            [("resolve", &self.resolve), ("fetch", &self.fetch), ("required", &self.required)]
        {
            if targets.as_ref().is_some_and(Vec::is_empty) {
                return Err(format!(
                    "supportedArchitectures.{field} must name at least one platform",
                ));
            }
        }
        let Some(covered) = covered else { return Ok(()) };
        for (field, targets) in [("fetch", &self.fetch), ("required", &self.required)] {
            let Some(targets) = targets else { continue };
            if let Some(target) = uncovered_target(targets, &covered) {
                return Err(format!(
                    "supportedArchitectures.{field} target {target} is outside supportedArchitectures.resolve",
                ));
            }
        }
        Ok(())
    }
}

fn covers_host(resolve: &[SupportedPlatform], host: &super::platform::NamedPlatform) -> bool {
    resolve
        .iter()
        .any(|target| match target {
            SupportedPlatform::Named(named) => named.is_machine(host),
            SupportedPlatform::Current => false,
        })
}

fn uncovered_target<'a>(
    targets: &'a [SupportedPlatform],
    covered: &[super::platform::NamedPlatform],
) -> Option<&'a super::platform::NamedPlatform> {
    targets
        .iter()
        .find_map(|target| match target {
            SupportedPlatform::Named(named) if !covered.contains(named) => Some(named),
            _ => None,
        })
}
