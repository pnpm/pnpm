//! Deriving candidate GitHub tag names from a version selector.

use node_semver::Range;
use pnpm_tool_protocol::is_two_part_tool_version;

use crate::{
    entry::Entry,
    select::literal_version,
};

pub(super) fn tag_version(selector: &str) -> Option<&str> {
    let literal = literal_version(selector)?;
    Some(
        literal
            .strip_prefix('v')
            .filter(|version| is_two_part_tool_version(version))
            .unwrap_or(literal),
    )
}

pub(super) fn is_tag_path(tag: &str) -> bool {
    let is_addressable = |character: char| {
        character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_' | '+' | '@' | '/')
    };
    tag.chars().all(is_addressable)
        && tag
            .split('/')
            .all(|part| !matches!(part, "" | "." | ".."))
}

/// The tags an exact version or a tag name can have in the entry's
/// repository. None for a range, which no single tag answers.
pub(in crate::resolver) fn exact_tags(entry: &Entry, selector: &str) -> Vec<String> {
    let literal = tag_version(selector);
    let is_range = literal.is_none() && Range::parse(selector).is_ok();
    let selector = literal.unwrap_or(selector);
    if is_range || selector == "latest" || !is_tag_path(selector) {
        return Vec::new();
    }
    let named = entry
        .version_prefixes()
        .into_iter()
        .flat_map(|prefix| prefixed_tags(prefix, selector));
    let direct = std::iter::once(selector.to_string());
    let ordered: Vec<String> = if selector.starts_with(|character: char| character.is_ascii_digit())
    {
        named.chain(direct).collect()
    } else {
        direct.chain(named).collect()
    };
    let mut tags = Vec::new();
    for tag in ordered {
        if is_tag_path(&tag) && tag_rule_may_match(entry, &tag) && !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    tags
}

/// Move the literal tag named by `selector` to the front so direct lookups
/// match `select`'s exact-tag precedence before trying `v`-prefixed forms.
pub(super) fn prefer_literal_tag(tags: &mut [String], selector: &str) {
    let literal = literal_tag(selector);
    if let Some(index) = tags
        .iter()
        .position(|tag| tag == literal)
    {
        tags[..=index].rotate_right(1);
    }
}

pub(super) fn literal_tag(selector: &str) -> &str {
    let selector = selector.trim();
    literal_version(selector).unwrap_or(selector)
}

fn tag_rule_may_match(entry: &Entry, tag: &str) -> bool {
    match entry.tag_rule(tag) {
        Ok(None) => false,
        Ok(Some(_)) | Err(_) => true,
    }
}

fn prefixed_tags(prefix: &str, selector: &str) -> Vec<String> {
    let plain = format!("{prefix}{selector}");
    if selector.starts_with('v') {
        return vec![plain];
    }
    let with_v = format!("{prefix}v{selector}");
    if selector.starts_with(|character: char| character.is_ascii_digit()) {
        vec![with_v, plain]
    } else {
        vec![plain, with_v]
    }
}
