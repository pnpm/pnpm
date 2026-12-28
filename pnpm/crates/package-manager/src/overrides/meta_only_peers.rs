use super::{
    ResolvedOverride,
    VersionsOverrider,
};
use pnpm_package_manifest::DependencyGroup;
use serde_json::Value;

impl VersionsOverrider {
    /// Optional peers without a declared range resolve as "*".
    pub(super) fn overridden_meta_only_peers<'a>(
        &self,
        value: &'a Value,
        applicable_parent_scoped: &[&ResolvedOverride],
    ) -> impl Iterator<Item = &'a str> {
        let peers = value.get("peerDependencies").and_then(Value::as_object);
        value
            .get("peerDependenciesMeta")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter(move |(name, _)| !peers.is_some_and(|ranges| ranges.contains_key(*name)))
            .filter_map(move |(name, meta)| {
                let optional = meta
                    .get("optional")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let rule = self.choose_override(
                    Some(DependencyGroup::Peer),
                    applicable_parent_scoped,
                    name,
                    "*",
                );
                let applies = match rule {
                    Some(rule) => optional || rule.inner.new_bare_specifier == "-",
                    None => optional && self.converge.contains_key(name),
                };
                applies.then_some(name.as_str())
            })
    }
}
