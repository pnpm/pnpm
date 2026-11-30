use super::{
    ResolvedOverride,
    VersionsOverrider,
};
use pnpm_config_parse_overrides::VersionOverride;
use pnpm_package_manifest::DependencyGroup;

/// Answers whether an override governs a dependency declared as a given
/// specifier, whether or not it rewrites the text. An override that repeats
/// the declaration verbatim still governs it, and a range-scoped override
/// (`foo@^2`) governs one declaration of `foo` and not another, so the
/// declared specifier is part of the question.
///
/// Built by [`VersionsOverrider::dependency_matcher`] for one manifest.
pub struct OverriddenDependencyMatcher<'a> {
    pub(super) overrider: &'a VersionsOverrider,
    pub(super) applicable_parent_scoped: Vec<&'a ResolvedOverride>,
}

impl<'a> OverriddenDependencyMatcher<'a> {
    #[must_use]
    pub fn matches(&self, group: DependencyGroup, dep_name: &str, dep_spec: &str) -> bool {
        self.overrider
            .choose_override(Some(group), &self.applicable_parent_scoped, dep_name, dep_spec)
            .is_some()
            || self.overrider.converge_applies(dep_name, dep_spec)
    }

    /// A predicate for the dependencies a deletion override removes from a missing project's lockfile entry.
    pub fn missing_project_deletions(
        overrider: Option<&'a VersionsOverrider>,
    ) -> impl Fn(DependencyGroup, &str, &str) -> bool + 'a {
        let matcher = overrider.map(|rules| rules.dependency_matcher(&serde_json::Value::Null));
        move |group, name, specifier| {
            matcher
                .as_ref()
                .and_then(|matcher| matcher.governing_override(group, name, specifier))
                .is_some_and(|rule| rule.new_bare_specifier == "-")
        }
    }

    pub(crate) fn replaces_local_dependency(
        &self,
        group: DependencyGroup,
        name: &str,
        specifier: &str,
    ) -> bool {
        self.governing_override(group, name, specifier)
            .is_some_and(|rule| {
                let target = &rule.new_bare_specifier;
                target != "-"
                    && !pnpm_local_spec::is_local_filesystem_specifier(target)
                    && !target.starts_with("workspace:")
            })
    }

    /// The override an install applies to `dep_name` declared as `dep_spec`
    /// in `group`: the most specific entry that matches it. A convergence
    /// override is not reported.
    #[must_use]
    pub fn governing_override(
        &self,
        group: DependencyGroup,
        dep_name: &str,
        dep_spec: &str,
    ) -> Option<&VersionOverride> {
        self.overrider
            .choose_override(Some(group), &self.applicable_parent_scoped, dep_name, dep_spec)
            .map(|chosen| &chosen.inner)
    }
}
