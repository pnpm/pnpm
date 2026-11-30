use rayon::prelude::*;
use serde_json::{
    Map,
    Value,
};

/// Entry count from which the entries of a map are rendered across the rayon
/// pool. A smaller map stays serial, where the fan-out's fixed cost would
/// dominate.
const PARALLEL_ENTRY_THRESHOLD: usize = 64;

/// Where the collections of a document break into lines.
///
/// `level` is how deep the collection is nested, 0 for the document itself.
/// `key` is the map key the collection is bound to, which the document and
/// an item of a list do not have.
pub trait Layout: Sync {
    /// Whether a blank line separates the entries of the map.
    fn separates_with_blank_lines(&self, level: usize, key: Option<&str>) -> bool;

    /// Whether the map sits on one line, with everything nested in it.
    fn is_one_line_map(&self, level: usize, key: Option<&str>, map: &Map<String, Value>) -> bool;

    /// Whether the list sits on one line, with everything nested in it.
    fn is_one_line_list(&self, level: usize, key: Option<&str>) -> bool;
}

/// Whether a collection spans lines, one entry per line with a trailing
/// comma, or sits on one line.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Span {
    Lines,
    OneLine,
}

/// The document as text, in the syntax the [module](super) documents.
pub fn to_string(value: &Value, layout: &impl Layout) -> String {
    let mut out = String::new();
    write_value(&mut out, layout, value, (0, Span::Lines, None));
    out.push('\n');
    out
}

/// The nesting level of a value, whether a collection around it already
/// sits on one line, and the map key the value is bound to.
type Place<'key> = (usize, Span, Option<&'key str>);

fn write_value(out: &mut String, layout: &impl Layout, value: &Value, place: Place<'_>) {
    match value {
        Value::Object(map) => write_map(out, layout, map, place),
        Value::Array(items) => write_list(out, layout, items, place),
        Value::String(text) => push_string(out, text),
        scalar => out.push_str(&scalar.to_string()),
    }
}

fn write_map(
    out: &mut String,
    layout: &impl Layout,
    map: &Map<String, Value>,
    (level, span, key): Place<'_>,
) {
    if map.is_empty() {
        out.push_str("{}");
        return;
    }
    if span == Span::OneLine || layout.is_one_line_map(level, key, map) {
        write_one_line_map(out, layout, map, level);
        return;
    }
    let blank_lines = layout.separates_with_blank_lines(level, key);
    out.push('{');
    if map.len() < PARALLEL_ENTRY_THRESHOLD {
        for (index, entry) in map.iter().enumerate() {
            separate(out, index, blank_lines);
            write_entry(out, layout, entry, level);
        }
    } else {
        for (index, text) in render_entries(layout, map, level).iter().enumerate() {
            separate(out, index, blank_lines);
            out.push_str(text);
        }
    }
    next_line(out, level);
    out.push('}');
}

/// The entries of a large map, each rendered into its own buffer on the
/// pool.
fn render_entries(layout: &impl Layout, map: &Map<String, Value>, level: usize) -> Vec<String> {
    map.iter()
        .collect::<Vec<_>>()
        .par_iter()
        .map(|entry| {
            let mut text = String::new();
            write_entry(&mut text, layout, *entry, level);
            text
        })
        .collect()
}

fn separate(out: &mut String, index: usize, blank_lines: bool) {
    if index > 0 && blank_lines {
        out.push('\n');
    }
}

/// One entry of a multi-line map, from its leading newline to its trailing
/// comma.
fn write_entry(
    out: &mut String,
    layout: &impl Layout,
    (entry_key, entry): (&String, &Value),
    level: usize,
) {
    next_line(out, level + 1);
    push_string(out, entry_key);
    out.push_str(": ");
    write_value(out, layout, entry, (level + 1, Span::Lines, Some(entry_key)));
    out.push(',');
}

fn write_one_line_map(
    out: &mut String,
    layout: &impl Layout,
    map: &Map<String, Value>,
    level: usize,
) {
    out.push('{');
    for (index, (entry_key, entry)) in map.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        push_string(out, entry_key);
        out.push_str(": ");
        write_value(out, layout, entry, (level, Span::OneLine, None));
    }
    out.push('}');
}

fn write_list(
    out: &mut String,
    layout: &impl Layout,
    items: &[Value],
    (level, span, key): Place<'_>,
) {
    let one_line = items.is_empty() || span == Span::OneLine || layout.is_one_line_list(level, key);
    out.push('[');
    for (index, item) in items.iter().enumerate() {
        if one_line {
            if index > 0 {
                out.push_str(", ");
            }
            write_value(out, layout, item, (level, Span::OneLine, None));
        } else {
            next_line(out, level + 1);
            write_value(out, layout, item, (level + 1, Span::Lines, None));
            out.push(',');
        }
    }
    if !one_line {
        next_line(out, level);
    }
    out.push(']');
}

fn next_line(out: &mut String, level: usize) {
    out.push('\n');
    out.extend(std::iter::repeat_n('\t', level));
}

/// `text` as a JSON string: `"` and `\` escaped, and a control character
/// as its escape or `\u00XX` form, as a JSON reader requires.
fn push_string(out: &mut String, text: &str) {
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str(r#"\""#),
            '\\' => out.push_str(r"\\"),
            '\n' => out.push_str(r"\n"),
            '\r' => out.push_str(r"\r"),
            '\t' => out.push_str(r"\t"),
            control if control < ' ' => {
                use std::fmt::Write;
                write!(out, r"\u{:04x}", control as u32).expect("writing to a String");
            }
            other => out.push(other),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests;
