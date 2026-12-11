use super::Capabilities;
use clap::builder::{
    PossibleValuesParser,
    TypedValueParser,
};
use pnpm_config::PermissionCapability;
use std::collections::BTreeMap;

pub(super) const ALL_CAPABILITIES: [PermissionCapability; 2] =
    [PermissionCapability::Build, PermissionCapability::Skills];

/// Parse a `--capability` value.
pub(crate) fn capability_parser() -> impl TypedValueParser<Value = PermissionCapability> {
    PossibleValuesParser::new(ALL_CAPABILITIES.map(PermissionCapability::as_str))
        .map(|value| {
            ALL_CAPABILITIES
                .into_iter()
                .find(|capability| capability.as_str() == value)
                .expect("the parser accepts only the capability names")
        })
}

/// The capabilities one run decides or lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CapabilitySelection {
    capabilities: Capabilities,
    named: bool,
}

impl CapabilitySelection {
    /// The capabilities named with `--capability`, or every capability when
    /// none is named.
    pub(crate) fn of(named: &[PermissionCapability]) -> Self {
        if named.is_empty() {
            return Self { capabilities: ALL_CAPABILITIES.into_iter().collect(), named: false };
        }
        Self { capabilities: named.iter().copied().collect(), named: true }
    }

    pub(crate) fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    pub(crate) fn contains(&self, capability: PermissionCapability) -> bool {
        self.capabilities.contains(&capability)
    }

    /// The capabilities to grant a package that requests none yet. `None`
    /// when the run named no capabilities, so the user has to choose them.
    pub(crate) fn named(&self) -> Option<&Capabilities> {
        self.named.then_some(&self.capabilities)
    }

    /// The `--capability` argument that reproduces this selection.
    pub(crate) fn argument(&self) -> Option<String> {
        let names = self
            .named()?
            .iter()
            .map(|capability| capability.as_str())
            .collect::<Vec<_>>();
        Some(format!("--capability={}", names.join(",")))
    }

    /// Drop the requests for capabilities outside the selection, and the
    /// packages left with none.
    pub(crate) fn retain_in(&self, pending: &mut BTreeMap<String, Capabilities>) {
        pending.retain(|_, requested| {
            requested.retain(|capability| self.capabilities.contains(capability));
            !requested.is_empty()
        });
    }
}

/// The command a user ran to approve permissions. Its diagnostics name it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ApproveCommand {
    #[default]
    Approve,
    ApproveBuilds,
}
