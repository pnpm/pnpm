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
    negated: &[String],
) -> Vec<VersionPolicyRule> {
    let selects_names = rules.iter().any(ParsedRule::selects_names);
    let mut compiled: Vec<VersionPolicyRule> = rules
        .into_iter()
        .map(|rule| compile_rule(rule, negated))
        .collect();
    if !negated.is_empty() && !selects_names {
        compiled.push(VersionPolicyRule {
            name_matcher: create_matcher(negated),
            exact_versions: Vec::new(),
        });
    }
    compiled
}

fn compile_rule(rule: ParsedRule<'_>, negated: &[String]) -> VersionPolicyRule {
    let mut names = vec![rule.package_name.to_string()];
    if rule.exact_versions.is_empty() {
        names.extend_from_slice(negated);
    }
    VersionPolicyRule { name_matcher: create_matcher(&names), exact_versions: rule.exact_versions }
}
