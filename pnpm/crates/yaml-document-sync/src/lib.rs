//! Update YAML values while retaining the presentation of unchanged entries.

pub use node_tags::NodeTags;
pub use scalar_aliases::ScalarAliases;
pub use yamlpatch::Error;

mod collection_aliases;
mod decode;
mod edits;
mod node_tags;
mod patch;
mod scalar_aliases;
mod source_keys;

#[cfg(test)]
mod counters;
#[cfg(test)]
mod tests;

use serde_json::Value;
use serde_saphyr::granit_parser::{
    Scanner,
    StrInput,
    TokenType,
};
use yamlpath::Document;

const BYTE_ORDER_MARK: char = '\u{feff}';

/// Decode a manifest, coercing scalar mapping keys to JSON property names.
pub fn parse(text: &str) -> Result<Value, Box<Error>> {
    decode::parse(text)
}

/// Synchronize a YAML document with a JSON-compatible value, preserving existing
/// mapping order and appending new keys. A leading byte order mark stays first.
pub fn sync(text: &str, value: &Value) -> Result<String, Box<Error>> {
    let (has_bom, document) = strip_bom(text);
    let original = parse(document)?;
    let synced = sync_document(document, &original, value, |_| Ok(None))?;
    Ok(restore_bom(has_bom, synced))
}

/// Synchronize a YAML document with `value`, reusing `original` already
/// decoded from `text` via [`parse`] (ignoring any leading byte order mark).
pub fn sync_parsed(text: &str, original: &Value, value: &Value) -> Result<String, Box<Error>> {
    sync_parsed_with(text, original, value, |_| Ok(None))
}

/// Like [`sync_parsed`], with a custom edit after detaching shared aliases.
/// Return `None` to use the standard edit. Both paths verify the final document.
pub fn sync_parsed_with(
    text: &str,
    original: &Value,
    value: &Value,
    edit: impl FnOnce(&Document) -> Result<Option<String>, Box<Error>>,
) -> Result<String, Box<Error>> {
    let (has_bom, document) = strip_bom(text);
    let synced = sync_document(document, original, value, edit)?;
    Ok(restore_bom(has_bom, synced))
}

fn strip_bom(text: &str) -> (bool, &str) {
    // `yamlpath` cannot query a document that starts with a byte order mark.
    match text.strip_prefix(BYTE_ORDER_MARK) {
        Some(document) => (true, document),
        None => (false, text),
    }
}

fn restore_bom(has_bom: bool, mut synced: String) -> String {
    if has_bom {
        synced.insert(0, BYTE_ORDER_MARK);
    }
    synced
}

fn sync_document(
    text: &str,
    original: &Value,
    value: &Value,
    edit: impl FnOnce(&Document) -> Result<Option<String>, Box<Error>>,
) -> Result<String, Box<Error>> {
    if original == value {
        return Ok(text.to_string());
    }
    let (expanded, aliases) = ScalarAliases::expand_changed(text, original, value)?;
    let insertion = if original.is_null() { empty_document_insertion(&expanded) } else { None };
    let (edited, scoped) = if let Some(offset) = insertion {
        (insert_into_empty_document(&expanded, offset, value)?, None)
    } else {
        #[cfg(test)]
        counters::inc_document_new();
        let mut document = Document::new(expanded).map_err(Error::from)?;
        collection_aliases::detach_changed(&mut document, original, value)?;
        let (edited, scoped) = match edit(&document)? {
            Some(edited) => (edited, None),
            None => patch::sync(document, original, value)?,
        };
        let restored = aliases.restore(&edited)?;
        (restored, scoped)
    };
    if !verify_synced(text, &edited, value, scoped.as_ref())? {
        return Err(Box::new(Error::InvalidOperation(
            "The YAML edit did not produce the requested manifest".to_string(),
        )));
    }
    Ok(edited)
}

fn verify_synced(
    original_text: &str,
    edited_text: &str,
    target: &Value,
    scoped: Option<&patch::ScopedSlice>,
) -> Result<bool, Box<Error>> {
    if let Some(scoped) = scoped
        && verify_scoped_slice(original_text, edited_text, target, scoped).unwrap_or(false)
    {
        #[cfg(test)]
        counters::inc_scoped_verify();
        return Ok(true);
    }
    #[cfg(test)]
    counters::inc_full_verify();
    decode::verify_matches(edited_text, target)
}

fn verify_scoped_slice(
    original_text: &str,
    edited_text: &str,
    target: &Value,
    scoped: &patch::ScopedSlice,
) -> Option<bool> {
    let slice = scoped_slice_str(original_text, edited_text, scoped)?;
    if slice.starts_with("---")
        || slice.starts_with("...")
        || slice.contains("\n---")
        || slice.contains("\n...")
    {
        return None;
    }
    let expected_value = target.get(&scoped.key)?;
    decode::verify_single_entry_matches(slice, &scoped.key, expected_value).ok()
}

fn scoped_slice_str<'a>(
    original_text: &str,
    edited_text: &'a str,
    scoped: &patch::ScopedSlice,
) -> Option<&'a str> {
    let delta =
        isize::try_from(edited_text.len()).ok()? - isize::try_from(original_text.len()).ok()?;
    let new_end = usize::try_from(isize::try_from(scoped.pair_end).ok()? + delta).ok()?;
    if new_end <= scoped.pair_start || new_end > edited_text.len() {
        return None;
    }
    let rest = edited_text.get(new_end..)?;
    if edited_text.get(..scoped.pair_start)? != original_text.get(..scoped.pair_start)?
        || rest != original_text.get(scoped.pair_end..)?
        || rest
            .trim_start_matches(['\r', '\n'])
            .starts_with([' ', '\t'])
    {
        return None;
    }
    if new_end < edited_text.len()
        && !boundary_preserved(original_text, edited_text, scoped.pair_end, new_end)
    {
        return None;
    }
    Some(&edited_text[scoped.pair_start..new_end])
}

fn boundary_preserved(
    original_text: &str,
    edited_text: &str,
    original_end: usize,
    edited_end: usize,
) -> bool {
    if original_text.as_bytes()[original_end - 1] == b'\n' {
        edited_text.as_bytes()[edited_end - 1] == b'\n'
    } else {
        matches!(edited_text.as_bytes()[edited_end], b'\n' | b'\r')
    }
}

fn insert_into_empty_document(
    text: &str,
    offset: usize,
    value: &Value,
) -> Result<String, Box<Error>> {
    let (before, after) = text.split_at(offset);
    let separator = if before.is_empty() || before.ends_with('\n') { "" } else { "\n" };
    Ok(format!("{before}{separator}{}{after}", serialize(value)?))
}

fn empty_document_insertion(text: &str) -> Option<usize> {
    let mut insertion = text.len();
    for token in Scanner::new(StrInput::new(text)).map_while(Result::ok) {
        let (span, token) = token.into_parts();
        match token {
            TokenType::DocumentEnd => insertion = scalar_aliases::byte_range(span).start,
            TokenType::StreamStart
            | TokenType::StreamEnd
            | TokenType::DocumentStart
            | TokenType::VersionDirective(..)
            | TokenType::TagDirective(..)
            | TokenType::Comment(_) => {}
            _ => return None,
        }
    }
    Some(insertion)
}

fn inline(value: &Value) -> Result<String, Box<Error>> {
    if value.is_object()
        || value.is_array()
        || value
            .as_str()
            .is_some_and(|s| s.contains(['\n', '\r', ',', '[', ']', '{', '}']))
    {
        serde_json::to_string(value)
            .map_err(|error| error.to_string())
            .map_err(Error::InvalidOperation)
            .map_err(Box::new)
    } else {
        Ok(serialize(value)?.trim_end().to_string())
    }
}

/// Serialize a new YAML document.
pub fn serialize(value: &Value) -> Result<String, Box<Error>> {
    // `yaml_serde` writes U+2028 and U+2029 as line breaks followed by indentation,
    // which YAML 1.2 parsers keep as content. `serde_saphyr` escapes them.
    if contains_unicode_line_separator(value) {
        return serde_saphyr::to_string(value)
            .map_err(|error| error.to_string())
            .map_err(Error::InvalidOperation)
            .map_err(Box::new);
    }
    yaml_serde::to_string(value).map_err(Error::from).map_err(Box::new)
}

fn contains_unicode_line_separator(value: &Value) -> bool {
    let is_separator = |text: &str| text.contains(['\u{2028}', '\u{2029}']);
    match value {
        Value::String(text) => is_separator(text),
        Value::Array(values) => values.iter().any(contains_unicode_line_separator),
        Value::Object(mapping) => mapping
            .iter()
            .any(|(key, value)| is_separator(key) || contains_unicode_line_separator(value)),
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}
