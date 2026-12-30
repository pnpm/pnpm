//! The next format's syntax: JSON, indented with one tab per level, with a
//! trailing comma after every entry of a multi-line collection. That is YAML
//! flow style with every scalar double-quoted, so a YAML reader parses the
//! file as the same document and `pnpm-lock.yaml` keeps its name and its
//! readers, while a JSON reader that allows the trailing comma parses it
//! several times faster. A tab is a tenth of the file's bytes smaller than
//! two spaces and is separation whitespace inside a flow collection, where
//! YAML allows it. A blank line separates
//! the entries of the top-level map and of `projects` and `packages`,
//! and the keys [`is_single_line_map`] and [`is_single_line_key`] name on one
//! line. Every other map is written one entry per line and closes with its own
//! `},` line, so two branches that change adjacent entries or different fields
//! of the same entry merge without a conflict.

use super::{
    PARALLEL_ENTRY_THRESHOLD,
    nesting::{
        is_single_line_key,
        is_single_line_map,
    },
};
use rayon::prelude::*;
use serde_json::{
    Map,
    Value,
};

/// Whether a collection spans lines, one entry per line with a trailing
/// comma, or sits on one line.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    Lines,
    OneLine,
}

/// Render package entries independently so the full package graph never
/// needs to coexist with a second copy as JSON values.
pub(crate) fn write_next(
    header: &impl serde::Serialize,
    packages: &std::collections::HashMap<crate::PackageKey, crate::NextPackageOut<'_>>,
) -> Result<String, serde_json::Error> {
    let mut document = serde_json::to_value(header)?;
    crate::prune_time(&mut document);
    let (Value::Object(root), _) = super::sort_lockfile_keys(document) else {
        unreachable!("lockfile headers are objects")
    };
    let mut out = String::from("{");
    let mut pending = !packages.is_empty();
    for (key, value) in &root {
        if pending && super::priority_cmp(&super::ROOT_KEYS, key, "packages").is_gt() {
            write_packages(&mut out, packages)?;
            pending = false;
        }
        if out.len() > 1 {
            out.push('\n');
        }
        write_entry(&mut out, (key, value), 0);
    }
    if pending {
        write_packages(&mut out, packages)?;
    }
    out.push_str("\n}\n");
    Ok(out)
}

fn write_packages(
    out: &mut String,
    packages: &std::collections::HashMap<crate::PackageKey, crate::NextPackageOut<'_>>,
) -> Result<(), serde_json::Error> {
    let mut entries: Vec<_> = packages
        .iter()
        .map(|(key, entry)| (crate::next_reference(key, &key.suffix), entry))
        .collect();
    entries.sort_unstable_by(|left, right| left.0.cmp(&right.0));
    out.push_str("\n\n\t\"packages\": {");
    let render = |(key, entry): &(String, &crate::NextPackageOut<'_>)| {
        let value = super::next_order::sort_next_package(serde_json::to_value(entry)?);
        let mut text = String::new();
        write_entry(&mut text, (key, &value), 1);
        Ok::<_, serde_json::Error>(text)
    };
    if entries.len() < PARALLEL_ENTRY_THRESHOLD {
        for (index, entry) in entries.iter().enumerate() {
            separate(out, index, true);
            out.push_str(&render(entry)?);
        }
    } else {
        for (batch, chunk) in entries.chunks(PARALLEL_ENTRY_THRESHOLD).enumerate() {
            let parts = chunk
                .par_iter()
                .map(render)
                .collect::<Result<Vec<_>, _>>()?;
            for (index, text) in parts.into_iter().enumerate() {
                separate(out, batch * PARALLEL_ENTRY_THRESHOLD + index, true);
                out.push_str(&text);
            }
        }
    }
    out.push_str("\n\t},");
    Ok(())
}

/// Render a sorted next-format document.
pub(super) fn to_string(value: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, value, 0, Layout::Lines, None);
    out.push('\n');
    out
}

/// `key` is the map key the value is bound to, which drives the one-line
/// and blank-line decisions.
fn write_value(out: &mut String, value: &Value, level: usize, layout: Layout, key: Option<&str>) {
    match value {
        Value::Object(map) => write_map(out, map, level, layout, key),
        Value::Array(items) => write_list(out, items, level, layout, key),
        Value::String(text) => push_string(out, text),
        scalar => out.push_str(&scalar.to_string()),
    }
}

fn write_map(
    out: &mut String,
    map: &Map<String, Value>,
    level: usize,
    layout: Layout,
    key: Option<&str>,
) {
    if map.is_empty() {
        out.push_str("{}");
        return;
    }
    if layout == Layout::OneLine || level == 3 && is_single_line_map(key, map) {
        write_one_line_map(out, map, level);
        return;
    }
    let blank_lines = separates_with_blank_lines(level, key);
    out.push('{');
    if map.len() < PARALLEL_ENTRY_THRESHOLD {
        for (index, entry) in map.iter().enumerate() {
            separate(out, index, blank_lines);
            write_entry(out, entry, level);
        }
    } else {
        for (index, text) in render_entries(map, level).iter().enumerate() {
            separate(out, index, blank_lines);
            out.push_str(text);
        }
    }
    next_line(out, level);
    out.push('}');
}

/// The top-level map and the `projects` and `packages` sections keep a
/// blank line between their entries; a project or package with a section's
/// name does not.
fn separates_with_blank_lines(level: usize, key: Option<&str>) -> bool {
    level == 0 || level == 1 && matches!(key, Some("projects" | "packages"))
}

/// The entries of a workspace-scale map, each rendered into its own buffer
/// on the pool; a small map appends straight into the one buffer instead.
fn render_entries(map: &Map<String, Value>, level: usize) -> Vec<String> {
    map.iter()
        .collect::<Vec<_>>()
        .par_iter()
        .map(|entry| {
            let mut text = String::new();
            write_entry(&mut text, *entry, level);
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
fn write_entry(out: &mut String, (entry_key, entry): (&String, &Value), level: usize) {
    next_line(out, level + 1);
    push_string(out, entry_key);
    out.push_str(": ");
    write_value(out, entry, level + 1, Layout::Lines, Some(entry_key));
    out.push(',');
}

fn write_one_line_map(out: &mut String, map: &Map<String, Value>, level: usize) {
    out.push('{');
    for (index, (entry_key, entry)) in map.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        push_string(out, entry_key);
        out.push_str(": ");
        write_value(out, entry, level, Layout::OneLine, None);
    }
    out.push('}');
}

/// A list is one entry per line, except an empty one, one inside a one-line
/// map, and one under a key that takes a single line.
fn write_list(out: &mut String, items: &[Value], level: usize, layout: Layout, key: Option<&str>) {
    let one_line = items.is_empty()
        || layout == Layout::OneLine
        || level == 3 && key.is_some_and(is_single_line_key);
    out.push('[');
    for (index, item) in items.iter().enumerate() {
        if one_line {
            if index > 0 {
                out.push_str(", ");
            }
            write_value(out, item, level, Layout::OneLine, None);
        } else {
            next_line(out, level + 1);
            write_value(out, item, level + 1, Layout::Lines, None);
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
