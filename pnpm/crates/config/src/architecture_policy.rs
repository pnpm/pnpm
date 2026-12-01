use crate::Config;
use pnpm_lockfile::PlatformSelector;
use pnpm_package_is_installable::{
    ArchitecturePolicy,
    NamedPlatform,
    SupportedArchitectures,
    SupportedPlatform,
};

impl Config {
    pub fn architecture_policy(&self) -> Option<&ArchitecturePolicy> {
        self.supported_architectures.as_ref()?.policy()
    }

    pub fn tool_platforms(&self) -> (Option<Vec<PlatformSelector>>, Vec<PlatformSelector>) {
        let Some(policy) = self.architecture_policy() else { return (None, Vec::new()) };
        let selectors = |targets: &Vec<SupportedPlatform>| {
            SupportedArchitectures::Platforms(targets.clone())
                .host_platforms()
                .iter()
                .map(Self::platform_selector)
                .collect()
        };
        (
            policy.resolve.as_ref().map(selectors),
            policy.required
                .as_ref()
                .map(selectors)
                .unwrap_or_default(),
        )
    }

    pub fn platform_selector(platform: &NamedPlatform) -> PlatformSelector {
        PlatformSelector {
            os: platform.os().to_string(),
            cpu: platform.cpu().to_string(),
            libc: platform.libc().map(str::to_string),
        }
    }
}
