//! Compile parsed exclusion rules into matchers.

use crate::{
    ParsedRule,
    VersionPolicyRule,
};
use pnpm_matcher::create_matcher;

pub(crate) const CRATE_PREFIX: &str = "crate:";

impl ParsedRule<'_> {
    /// Whether the rule picks packages by name or pattern alone. A `crate:`
    /// rule names no npm package.
    pub(crate) fn selects_names(&self) -> bool {
        self.exact_versions.is_empty()
            && !self.package_name.starts_with('!')
            && !self.package_name.starts_with(CRATE_PREFIX)
    }
}

/// The `!` rules in `negated` win over every rule without versions, wherever
/// they stand in the list. Without a rule that selects names, they match all
/// names except their own.
pub(crate) fn compile_rules(
    rules: Vec<ParsedRule<'_>>,
    negated: Vec<String>,
) -> Vec<VersionPolicyRule> {
    let only_negated_names = !negated.is_empty() && !rules.iter().any(ParsedRule::selects_names);
    let (every_version, versioned): (Vec<_>, Vec<_>) =
        rules.into_iter().partition(|rule| rule.exact_versions.is_empty());
    let mut names: Vec<String> = Vec::new();
    // A `crate:` rule left here would keep the `!` rules from matching all
    // other names. They match the crate too.
    if !only_negated_names {
        names.extend(every_version.iter().map(|rule| rule.package_name.to_string()));
    }
    names.extend(negated);

    let mut compiled = Vec::with_capacity(versioned.len() + 1);
    if !names.is_empty() {
        compiled.push(VersionPolicyRule {
            name_matcher: create_matcher(&names),
            exact_versions: Vec::new(),
        });
    }
    compiled.extend(
        versioned
            .into_iter()
            .map(|rule| VersionPolicyRule {
                name_matcher: create_matcher(&[rule.package_name.to_string()]),
                exact_versions: rule.exact_versions,
            }),
    );
    compiled
}
