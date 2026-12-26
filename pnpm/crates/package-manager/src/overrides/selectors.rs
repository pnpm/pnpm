use super::{
    ResolvedOverride,
    VersionsOverrider,
    choice::{
        EdgeOverride,
        OverrideChoice,
    },
};
use node_semver::{
    Range,
    Version,
};
use pnpm_catalogs_resolver::{
    CatalogAnchor,
    CatalogResolutionResult,
    WantedDependency,
    resolve_from_catalog,
};
use pnpm_catalogs_types::Catalogs;
use pnpm_config_parse_overrides::{
    OverrideDependencyType,
    PackageSelector,
};
use pnpm_matcher::WildcardMatcher;
use pnpm_package_manifest::DependencyGroup;
use pnpm_resolving_npm_resolver::split_npm_alias;
use pnpm_semver_include_prerelease::{
    ParsedSemverRange,
    parse_strict_semver_range,
};
use pnpm_workspace_spec::{
    WorkspaceSpec,
    is_workspace_path_specifier,
};
use serde_json::Value;
use std::{
    borrow::Cow,
    cell::OnceCell,
};

impl VersionsOverrider {
    /// A missing manifest cannot distinguish an override's output from an identical declaration.
    pub(crate) fn could_have_written(
        &self,
        group: DependencyGroup,
        name: &str,
        specifier: &str,
        project_dir: &std::path::Path,
    ) -> bool {
        let views = EdgeViews::new(name, specifier);
        self.generic
            .iter()
            .chain(&self.parent_scoped)
            .any(|rule| {
                if !matches_dep_type(rule.inner.target_pkg.dep_type, Some(group)) {
                    return false;
                }
                let output = rule.render(Some(project_dir));
                rule.target_name_matcher.matches(name) && output == specifier
                    || could_write_through_alias(rule, &views, &output, specifier)
            })
            || self.converge
                .get(name)
                .is_some_and(|rule| rule.new_bare_specifier == specifier)
    }

    pub(crate) fn missing_dependency_requires_manifest(
        &self,
        group: DependencyGroup,
        name: &str,
        specifier: &str,
        project_dir: &std::path::Path,
        rewritten: bool,
    ) -> bool {
        if !rewritten && self.parent_scoped.is_empty() {
            return false;
        }
        let effective = resolve_catalog_spec(&self.catalogs, name, specifier);
        let views = EdgeViews::new(name, &effective);
        let generic = self.pick_generic_for_views(group, &views);
        // An alias in a rewritten specifier can be the removed rule's
        // output, so a rule that matches through it proves nothing about
        // the declaration.
        if rewritten
            && generic
                .as_ref()
                .is_none_or(|chosen| {
                    chosen.rule().inner.target_pkg.bare_specifier.is_some()
                        || chosen.aliased_package.is_some()
                })
        {
            return true;
        }
        // A generic rule that names the dependency as declared wins over
        // every rule that names the aliased package.
        let alias_view_is_shadowed =
            generic.as_ref().is_some_and(|chosen| chosen.aliased_package.is_none());
        let expected = generic
            .map(|chosen| chosen.render(Some(project_dir)))
            .or_else(|| self.converged_spec(name, specifier));
        let expected = expected.as_deref().unwrap_or(specifier);
        self.parent_scoped
            .iter()
            .filter(|rule| matches_dep_type(rule.inner.target_pkg.dep_type, Some(group)))
            .any(|rule| {
                views
                    .iter()
                    .filter(|view| !alias_view_is_shadowed || view.aliased_package().is_none())
                    .filter(|view| rule.target_name_matcher.matches(view.name))
                    .any(|view| {
                        let output = rule.render_for(view.aliased_package(), Some(project_dir));
                        output != expected
                            && (rewritten
                                || output == specifier
                                || matches_resolved_target(rule, Some(group), view.name, view.spec))
                    })
            })
    }

    fn pick_generic_for_views(
        &self,
        group: DependencyGroup,
        views: &EdgeViews<'_>,
    ) -> Option<EdgeOverride<'_>> {
        views
            .iter()
            .find_map(|view| {
                self.pick_most_specific_generic(Some(group), view.name, view.spec)
                    .map(|choice| EdgeOverride::new(choice, &view))
            })
    }

    pub(super) fn applicable_parent_scoped<'b>(
        &'b self,
        manifest: &Value,
    ) -> Vec<&'b ResolvedOverride> {
        let Some(manifest_name) = manifest.get("name").and_then(Value::as_str) else {
            return Vec::new();
        };
        let manifest_version = manifest.get("version").and_then(Value::as_str);

        self.parent_scoped
            .iter()
            .filter(|entry| {
                let Some(parent) = entry.inner.parent_pkg.as_ref() else { return false };
                let name_matches = entry.parent_name_matcher
                    .as_ref()
                    .is_some_and(|matcher| matcher.matches(manifest_name));
                let range_matches = match (parent.bare_specifier.as_deref(), manifest_version) {
                    (None, _) => true,
                    (Some(_), None) => false,
                    (Some(range), Some(version)) => semver_satisfies(version, range),
                };
                name_matches && range_matches
            })
            .collect()
    }

    pub(super) fn choose_override<'b>(
        &'b self,
        group: Option<DependencyGroup>,
        applicable_parent_scoped: &[&'b ResolvedOverride],
        dep_name: &str,
        dep_spec: &str,
    ) -> Option<&'b ResolvedOverride> {
        self.choose_edge_override(group, applicable_parent_scoped, dep_name, dep_spec)
            .map(|chosen| chosen.rule())
    }

    /// The override that governs the dependency `dep_name` declared as
    /// `dep_spec`. An override that names the dependency as declared wins
    /// over one that names the package an alias points to.
    pub(super) fn choose_edge_override<'b>(
        &'b self,
        group: Option<DependencyGroup>,
        applicable_parent_scoped: &[&'b ResolvedOverride],
        dep_name: &str,
        dep_spec: &str,
    ) -> Option<EdgeOverride<'b>> {
        let effective_spec = resolve_catalog_spec(&self.catalogs, dep_name, dep_spec);
        EdgeViews::new(dep_name, &effective_spec)
            .iter()
            .find_map(|view| {
                Self::pick_most_specific(group, applicable_parent_scoped, view.name, view.spec)
                    .or_else(|| self.pick_most_specific_generic(group, view.name, view.spec))
                    .map(|choice| EdgeOverride::new(choice, &view))
            })
    }

    fn pick_most_specific<'b>(
        group: Option<DependencyGroup>,
        candidates: &[&'b ResolvedOverride],
        dep_name: &str,
        dep_spec: &str,
    ) -> Option<OverrideChoice<'b>> {
        let matching: Vec<&'b ResolvedOverride> = candidates
            .iter()
            .copied()
            .filter(|entry| matches_resolved_target(entry, group, dep_name, dep_spec))
            .collect();
        pick_most_specific_match(&matching)
    }

    fn pick_most_specific_generic(
        &self,
        group: Option<DependencyGroup>,
        dep_name: &str,
        dep_spec: &str,
    ) -> Option<OverrideChoice<'_>> {
        let matching: Vec<&ResolvedOverride> = self.generic
            .iter()
            .filter(|entry| matches_resolved_target(entry, group, dep_name, dep_spec))
            .collect();
        pick_most_specific_match(&matching)
    }
}

pub(super) struct EdgeView<'a> {
    name: &'a str,
    spec: &'a str,
    names: EdgeName,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EdgeName {
    Declared,
    AliasedPackage,
}

impl EdgeView<'_> {
    /// The package an alias points to, when this view names it.
    pub(super) fn aliased_package(&self) -> Option<&str> {
        (self.names == EdgeName::AliasedPackage).then_some(self.name)
    }
}

/// The views of a dependency edge, in the order overrides are matched
/// against them: the dependency as declared, then the package and range an
/// `npm:` or `workspace:` alias points to.
struct EdgeViews<'a> {
    declared: (&'a str, &'a str),
    /// Parsed on first use: most edges are settled by the declared view.
    aliased: OnceCell<Option<(String, String)>>,
}

impl<'a> EdgeViews<'a> {
    fn new(dep_name: &'a str, dep_spec: &'a str) -> Self {
        Self { declared: (dep_name, dep_spec), aliased: OnceCell::new() }
    }

    fn aliased(&self) -> Option<&(String, String)> {
        self.aliased
            .get_or_init(|| {
                let (dep_name, dep_spec) = self.declared;
                alias_target(dep_name, dep_spec)
            })
            .as_ref()
    }

    fn aliased_package(&self) -> Option<&str> {
        self.aliased().map(|(name, _)| name.as_str())
    }

    fn iter(&self) -> impl Iterator<Item = EdgeView<'_>> {
        let (name, spec) = self.declared;
        let declared = EdgeView { name, spec, names: EdgeName::Declared };
        let aliased = std::iter::once_with(|| self.aliased())
            .flatten()
            .map(|(name, range)| EdgeView { name, spec: range, names: EdgeName::AliasedPackage });
        std::iter::once(declared).chain(aliased)
    }
}

/// The package and range an `npm:` or `workspace:` alias points to. A
/// `workspace:` range that admits every version is `*`, the form override
/// selectors compare.
fn alias_target(dep_name: &str, dep_spec: &str) -> Option<(String, String)> {
    if let Some(aliased) = dep_spec.strip_prefix("npm:") {
        let (name, range) = split_npm_alias(aliased, Some(dep_name), "latest");
        return name.map(|name| (name, range));
    }
    if is_workspace_path_specifier(dep_spec) {
        return None;
    }
    let workspace = WorkspaceSpec::parse(dep_spec)?;
    let range = match workspace.version.as_str() {
        "^" | "~" | "" => "*".to_string(),
        _ => workspace.version,
    };
    Some((workspace.alias?, range))
}

/// Whether `rule` writes `specifier`, whose views are `views`, for some
/// dependency it matches through an alias. `output` is what the rule
/// writes when it replaces the alias, which leaves no trace of the package
/// the alias pointed to, so the rule's name is not compared in that case.
fn could_write_through_alias(
    rule: &ResolvedOverride,
    views: &EdgeViews<'_>,
    output: &str,
    specifier: &str,
) -> bool {
    if !rule.keeps_alias() {
        return output == specifier;
    }
    views
        .aliased_package()
        .is_some_and(|package| {
            rule.target_name_matcher.matches(package)
                && rule.render_keeping_alias(package).as_deref() == Some(specifier)
        })
}

/// Parse a dependency edge's declared spec for the convergence
/// consult. Only plain semver ranges participate, `workspace:`,
/// `catalog:`, `npm:`, git/URL, and dist-tag specifiers have no
/// defined "satisfies" relation and yield `None`. An empty declared
/// spec counts as `*`.
pub(crate) fn parse_declared_range(spec: &str) -> Option<Range> {
    parse_strict_semver_range(spec)
}

/// A target matches when its dependency-type filter (if any) matches
/// `group`, its name pattern matches `dep_name`, and its range
/// intersects `dep_spec` (dereferenced through `catalogs` when `dep_spec`
/// uses the `catalog:` protocol).
pub(crate) fn matches_target(
    target: &PackageSelector,
    group: Option<DependencyGroup>,
    dep_name: &str,
    dep_spec: &str,
    catalogs: &Catalogs,
) -> bool {
    matches_dep_type(target.dep_type, group)
        && WildcardMatcher::new(&target.name).matches(dep_name)
        && is_intersecting_range(
            target.bare_specifier.as_deref(),
            &resolve_catalog_spec(catalogs, dep_name, dep_spec),
        )
}

/// The specifier a `catalog:` reference resolves to in `catalogs`, or
/// `dep_spec` when it is not a `catalog:` reference or has no valid entry.
fn resolve_catalog_spec<'a>(
    catalogs: &'a Catalogs,
    dep_name: &str,
    dep_spec: &'a str,
) -> Cow<'a, str> {
    if catalogs.is_empty() || !dep_spec.starts_with("catalog:") {
        return Cow::Borrowed(dep_spec);
    }
    match resolve_from_catalog(
        catalogs,
        &WantedDependency { alias: dep_name.to_string(), bare_specifier: dep_spec.to_string() },
        CatalogAnchor::AsWritten,
    ) {
        CatalogResolutionResult::Found(found) => Cow::Owned(found.resolution.specifier),
        CatalogResolutionResult::Misconfiguration(_) | CatalogResolutionResult::Unused => {
            Cow::Borrowed(dep_spec)
        }
    }
}

pub(super) fn matches_resolved_target(
    entry: &ResolvedOverride,
    group: Option<DependencyGroup>,
    dep_name: &str,
    dep_spec: &str,
) -> bool {
    matches_dep_type(entry.inner.target_pkg.dep_type, group)
        && entry.target_name_matcher.matches(dep_name)
        && is_intersecting_range(entry.inner.target_pkg.bare_specifier.as_deref(), dep_spec)
}

fn matches_dep_type(
    dep_type: Option<OverrideDependencyType>,
    group: Option<DependencyGroup>,
) -> bool {
    matches!(
        (dep_type, group),
        (None, _)
            | (Some(OverrideDependencyType::Prod), Some(DependencyGroup::Prod))
            | (Some(OverrideDependencyType::Optional), Some(DependencyGroup::Optional))
            | (Some(OverrideDependencyType::Peer), Some(DependencyGroup::Peer)),
    )
}

/// Field order is the sort priority: `false` sorts before `true`, so a
/// more specific selector sorts ahead of a broader one.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Specificity {
    has_wildcard_parent: bool,
    has_wildcard_target: bool,
    is_untyped_target: bool,
}

fn specificity_key(entry: &ResolvedOverride) -> Specificity {
    let has_wildcard_parent = entry.inner.parent_pkg
        .as_ref()
        .is_some_and(|parent| parent.name.contains('*'));
    let has_wildcard_target = entry.inner.target_pkg.name.contains('*');
    let is_untyped_target = entry.inner.target_pkg.dep_type.is_none();
    Specificity { has_wildcard_parent, has_wildcard_target, is_untyped_target }
}

/// Pre-parsed range constraint on an override selector half (`parent` or `target`),
/// constructed once per override so manifest dependency lookups compare interval
/// bounds without reparsing range strings or retaining quadratic edge tables.
pub(super) enum SelectorBound {
    Unbounded,
    Semver(ParsedSemverRange),
    NonSemver(String),
}

impl SelectorBound {
    pub(super) fn parse(specifier: Option<&str>) -> Self {
        let Some(trimmed) = specifier
            .map(str::trim)
            .filter(|range| !range.is_empty())
        else {
            return Self::Unbounded;
        };
        match ParsedSemverRange::parse(trimmed) {
            Some(parsed) => Self::Semver(parsed),
            None => Self::NonSemver(trimmed.to_string()),
        }
    }

    fn covers(&self, narrow: &Self) -> bool {
        match (self, narrow) {
            (Self::Unbounded, _) => true,
            (Self::Semver(dom), Self::Semver(sub)) => dom.covers(sub),
            (Self::NonSemver(lhs), Self::NonSemver(rhs)) => lhs == rhs,
            (_, Self::Unbounded)
            | (Self::Semver(_), Self::NonSemver(_))
            | (Self::NonSemver(_), Self::Semver(_)) => false,
        }
    }
}

/// Select the first most-specific override among `matching`:
/// 1. Exact parent name before wildcard parent name.
/// 2. Exact target name before wildcard target name.
/// 3. Dependency-type-qualified target (`:peer`, `:optional`, `:prod`) before untyped.
/// 4. Narrower `(parent, target)` semver range (`b ⊃ a ⇒ a beats b`),
///    regardless of declaration order.
///
/// When several candidates remain after these rules, the first declared
/// wins and [`OverrideChoice::tied`] yields the others.
fn pick_most_specific_match<'b>(matching: &[&'b ResolvedOverride]) -> Option<OverrideChoice<'b>> {
    if matching.len() <= 1 {
        return matching
            .first()
            .copied()
            .map(OverrideChoice::untied);
    }
    let best_key = matching
        .iter()
        .map(|entry| specificity_key(entry))
        .min()?;
    let top_tier: Vec<&'b ResolvedOverride> = matching
        .iter()
        .copied()
        .filter(|entry| specificity_key(entry) == best_key)
        .collect();
    if top_tier.len() <= 1 {
        return top_tier
            .first()
            .copied()
            .map(OverrideChoice::untied);
    }
    let chosen = narrowest_of(&top_tier).next()?;
    Some(OverrideChoice { chosen, top_tier })
}

impl<'b> OverrideChoice<'b> {
    /// The other candidates no rule of [`pick_most_specific_match`] ranks
    /// below the chosen one, in declaration order.
    pub(super) fn tied(&self) -> impl Iterator<Item = &'b ResolvedOverride> + '_ {
        narrowest_of(&self.top_tier).filter(|candidate| !std::ptr::eq(*candidate, self.chosen))
    }
}

fn narrowest_of<'a, 'b>(
    top_tier: &'a [&'b ResolvedOverride],
) -> impl Iterator<Item = &'b ResolvedOverride> + 'a {
    top_tier
        .iter()
        .copied()
        .filter(|candidate| {
            !top_tier
                .iter()
                .any(|other| {
                    !std::ptr::eq(*other, *candidate) && is_strictly_narrower(other, candidate)
                })
        })
}

fn is_strictly_narrower(lhs: &ResolvedOverride, rhs: &ResolvedOverride) -> bool {
    selector_covers(rhs, lhs) && !selector_covers(lhs, rhs)
}

fn selector_covers(broad: &ResolvedOverride, narrow: &ResolvedOverride) -> bool {
    broad.parent_bound.covers(&narrow.parent_bound)
        && broad.target_bound.covers(&narrow.target_bound)
}

/// An absent `range1` (or empty target spec) matches everything. An
/// exact-equal range pair matches without parsing. Otherwise both
/// sides must parse as semver and have a non-empty intersection.
fn is_intersecting_range(range1: Option<&str>, range2: &str) -> bool {
    let Some(range1_str) = range1 else { return true };
    if range1_str.is_empty() || range2 == range1_str {
        return true;
    }
    let Some(parsed1) = parse_strict_semver_range(range1_str) else { return false };
    let Some(parsed2) = parse_strict_semver_range(range2) else { return false };
    parsed1.allows_any(&parsed2)
}

/// True when `version` (parsed as a concrete semver) satisfies
/// `range`, the guard in the parent-scoped filter.
/// A non-parseable version OR range fails the match conservatively,
/// the parent constraint is treated as not applying.
pub(super) fn semver_satisfies(version: &str, range: &str) -> bool {
    let Ok(parsed_version) = version.parse::<Version>() else { return false };
    let Some(parsed_range) = parse_strict_semver_range(range) else { return false };
    parsed_range.satisfies(&parsed_version)
}
