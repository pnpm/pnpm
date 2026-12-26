//! Evaluation of a rule list that contains a `!` rule.

use crate::{
    PolicyMatch,
    VersionPolicyRule,
};

pub(crate) fn has_negation(rules: &[VersionPolicyRule]) -> bool {
    rules.iter().any(|rule| rule.negated)
}

/// Rules apply in order, like `--filter` selectors. A `!` rule removes
/// the package from what the rules before it matched. A list that
/// starts with a `!` rule starts from every package.
pub(crate) fn ordered_match(rules: &[VersionPolicyRule], pkg_name: &str) -> PolicyMatch {
    let start = match rules.first() {
        Some(rule) if rule.negated => PolicyMatch::AnyVersion,
        _ => PolicyMatch::No,
    };
    rules
        .iter()
        .filter(|rule| rule.name_matcher.matches(pkg_name))
        .fold(start, apply_rule)
}

fn apply_rule(verdict: PolicyMatch, rule: &VersionPolicyRule) -> PolicyMatch {
    if rule.negated {
        return PolicyMatch::No;
    }
    if rule.exact_versions.is_empty() {
        return PolicyMatch::AnyVersion;
    }
    match verdict {
        PolicyMatch::AnyVersion => PolicyMatch::AnyVersion,
        PolicyMatch::No => PolicyMatch::ExactVersions(rule.exact_versions.clone()),
        PolicyMatch::ExactVersions(versions) => {
            PolicyMatch::ExactVersions(add_versions(versions, &rule.exact_versions))
        }
    }
}

fn add_versions(mut versions: Vec<String>, added: &[String]) -> Vec<String> {
    for version in added {
        if !versions.contains(version) {
            versions.push(version.clone());
        }
    }
    versions
}
