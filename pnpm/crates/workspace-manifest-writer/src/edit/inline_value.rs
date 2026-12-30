use super::scanning::{
    inline_value_on_line,
    structural_indent,
};
use crate::flow;
use serde_json::Value;

/// Byte offset of the inline value of the `key:` on the line starting at
/// `line_start`: the one written after the colon, or a single-line flow
/// mapping below the key. `None` when the key has any other body or no value,
/// or when [`flow`] would misread the mapping below it.
pub(super) fn inline_value_at(text: &str, line_start: usize) -> Option<usize> {
    inline_value_on_line(text, line_start).or_else(|| flow_mapping_below(text, line_start))
}

fn flow_mapping_below(text: &str, key_start: usize) -> Option<usize> {
    let mut lines = text[key_start..].split_inclusive('\n');
    let key_line = lines.next()?;
    let key_indent = structural_indent(key_line)?;
    let mut line_start = key_start + key_line.len();
    for line in lines {
        if let Some(indent) = structural_indent(line.trim_end_matches('\n')) {
            let start = line_start + indent;
            let collection = flow::parse(text, start)?;
            let value: Value = serde_saphyr::from_str(&text[collection.span().clone()]).ok()?;
            let is_body = indent > key_indent && value.is_object();
            return (is_body && splits_like_yaml(text, start, &value)).then_some(start);
        }
        line_start += line.len();
    }
    None
}

/// Whether [`flow::parse`] finds at `start` the entries of `value`, which is
/// what YAML decodes there, down through every nested mapping. An anchored or
/// aliased mapping or list does not count.
fn splits_like_yaml(text: &str, start: usize, value: &Value) -> bool {
    let Value::Object(entries) = value else {
        // Removing an anchored list would leave its aliases dangling.
        return !value.is_array() || text[start..].starts_with('[');
    };
    let Some(collection) = flow::parse(text, start) else {
        return false;
    };
    collection.value_starts().count() == entries.len()
        && collection
            .mapping_raw_entries(text)
            .all(|(key, _, _, span)| {
                entries
                    .get(key)
                    .is_some_and(|value| {
                        decodes_to(&text[span.clone()], value)
                            && splits_like_yaml(text, span.start, value)
                    })
            })
}

/// Whether `value_text` is on its own the whole of a flow entry's `value`. An
/// alias is not, because its anchor is elsewhere.
fn decodes_to(value_text: &str, value: &Value) -> bool {
    value.as_str() == Some(value_text)
        || serde_saphyr::from_str::<[Value; 1]>(&format!("[{value_text}]"))
            .is_ok_and(|[decoded]| decoded == *value)
}
