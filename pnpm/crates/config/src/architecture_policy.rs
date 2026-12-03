use crate::Config;
use pnpm_lockfile::{
    ByteOrder,
    PlatformSelector,
    selector_cpu,
};
use pnpm_package_is_installable::{
    Architecture,
    ArchitecturePolicy,
    NamedPlatform,
    SupportedPlatform,
};

impl Config {
    pub fn architecture_policy(&self) -> Option<&ArchitecturePolicy> {
        self.supported_architectures.as_ref()?.policy()
    }

    /// `supportedArchitectures.resolve`, when it is set.
    pub fn resolve_platforms(&self) -> Option<&[SupportedPlatform]> {
        self.architecture_policy()?.resolve.as_deref()
    }

    pub fn tool_platforms(&self) -> (Option<Vec<PlatformSelector>>, Vec<PlatformSelector>) {
        let Some(policy) = self.architecture_policy() else { return (None, Vec::new()) };
        let selectors = |targets: &[SupportedPlatform]| {
            SupportedPlatform::expand(targets)
                .iter()
                .map(Self::platform_selector)
                .collect()
        };
        (
            policy.resolve.as_deref().map(selectors),
            policy.required
                .as_deref()
                .map(selectors)
                .unwrap_or_default(),
        )
    }

    pub fn platform_selector(platform: &NamedPlatform) -> PlatformSelector {
        PlatformSelector {
            os: platform.os().to_string(),
            cpu: selector_cpu(platform.os(), platform.cpu(), byte_order(platform)).to_string(),
            libc: platform.libc().map(str::to_string),
        }
    }
}

fn byte_order(platform: &NamedPlatform) -> ByteOrder {
    if platform.architecture == Some(Architecture::Ppc64Be) {
        ByteOrder::Big
    } else {
        ByteOrder::Little
    }
}
