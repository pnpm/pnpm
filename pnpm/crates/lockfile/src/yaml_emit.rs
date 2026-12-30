//! Canonical key ordering and JSON rendering.

pub(crate) use flow::write_next;

use rayon::prelude::*;
use serde_json::{
    Map,
    Value,
};
use std::cmp::Ordering;

/// Entry count from which a map's independent per-entry work (deep key
/// sorting, rendering) fans out across the rayon pool. In
/// practice only a workspace's `importers:` / `packages:` /
/// `snapshots:` sections grow past this; the small maps nested inside
/// every package entry stay serial, where the fan-out's fixed cost
/// would dominate.
const PARALLEL_ENTRY_THRESHOLD: usize = 64;

mod flow;
mod nesting;
mod next_order;
use next_order::sort_next_sections;

/// Per-package / per-snapshot key priority, matching pnpm's lockfile
/// key sort.
const ORDERED_KEYS: [&str; 20] = [
    "resolution",
    "id",
    "name",
    "version",
    "engines",
    "cpu",
    "os",
    "libc",
    "deprecated",
    "hasBin",
    "prepare",
    "requiresBuild",
    "bundleDependencies",
    "peerDependencies",
    "peerDependenciesMeta",
    "dependencies",
    "optionalDependencies",
    "transitivePeerDependencies",
    "dev",
    "optional",
];

/// Top-level key priority, matching pnpm's lockfile root-key sort.
const ROOT_KEYS: [&str; 11] = [
    "lockfileVersion",
    "settings",
    "catalogs",
    "overrides",
    "packageExtensionsChecksum",
    "pnpmfileChecksum",
    "untrackedPnpmfileReadPackageHook",
    "patchedDependencies",
    "importers",
    "projects",
    "packages",
];

enum Syntax {
    Json,
    V13,
}

pub(crate) fn to_string(value: Value) -> String {
    let (value, syntax) = sort_lockfile_keys(value);
    let dump = match syntax {
        Syntax::V13 => flow::to_string(&value),
        Syntax::Json => {
            let mut text = serde_json::to_string_pretty(&value).expect("a JSON value serializes");
            text.push('\n');
            text
        }
    };
    pnpm_fs::background_drop(value);
    dump
}

/// Reorder a lockfile document's keys to match pnpm's on-write ordering:
/// `importers` / `packages` / `snapshots` / `catalogs` / `time` /
/// `patchedDependencies` / `settings` are sorted by their direct keys, each section's
/// entries are deep-sorted (by the priority map for packages/snapshots, by the
/// root priority for importers, lexically for catalogs), and finally the root
/// keys are ordered by priority.
fn sort_lockfile_keys(value: Value) -> (Value, Syntax) {
    let Value::Object(mut root) = value else { return (value, Syntax::Json) };

    let next = sort_next_sections(&mut root);
    for (section, priority) in [
        ("importers", &ROOT_KEYS[..]),
        ("packages", &ORDERED_KEYS[..]),
        ("snapshots", &ORDERED_KEYS[..]),
    ] {
        if !(next && matches!(section, "packages" | "importers" | "projects")) {
            sort_entries_by_priority(&mut root, section, priority);
        }
    }

    if !next {
        sort_plain_sections(&mut root);
    }
    let syntax = if next { Syntax::V13 } else { Syntax::Json };
    (Value::Object(sort_by_priority(root, &ROOT_KEYS, false)), syntax)
}

/// Sorts `catalogs` by catalog and entry, deep, and `time`,
/// `patchedDependencies` and `settings` by their direct keys.
fn sort_plain_sections(root: &mut Map<String, Value>) {
    if let Some(Value::Object(catalogs)) = root.remove("catalogs") {
        let sorted = map_values(sort_direct_keys(catalogs), sort_deep_keys);
        root.insert("catalogs".to_string(), Value::Object(sorted));
    }
    for section in ["time", "patchedDependencies", "settings"] {
        if let Some(Value::Object(map)) = root.remove(section) {
            root.insert(section.to_string(), Value::Object(sort_direct_keys(map)));
        }
    }
}

/// Sort one section's direct keys, then each entry's own keys by `priority`.
fn sort_entries_by_priority(root: &mut Map<String, Value>, section: &str, priority: &[&str]) {
    let Some(Value::Object(map)) = root.remove(section) else {
        return;
    };
    let sorted = map_values(sort_direct_keys(map), |entry| match entry {
        Value::Object(inner) => Value::Object(sort_by_priority(inner, priority, true)),
        other => other,
    });
    root.insert(section.to_string(), Value::Object(sorted));
}

/// Plain code-unit key comparison.
fn lex_cmp(left: &str, right: &str) -> Ordering {
    left.cmp(right)
}

/// Prioritized keys come first in priority order, the rest follow in
/// plain code-unit order.
fn priority_cmp(priority: &[&str], left: &str, right: &str) -> Ordering {
    let rank = |key: &str| {
        priority
            .iter()
            .position(|entry| *entry == key)
    };
    match (rank(left), rank(right)) {
        (Some(left), Some(right)) => left.cmp(&right),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => lex_cmp(left, right),
    }
}

fn map_values(
    map: Map<String, Value>,
    transform: impl Fn(Value) -> Value + Sync,
) -> Map<String, Value> {
    if map.len() < PARALLEL_ENTRY_THRESHOLD {
        return map
            .into_iter()
            .map(|(key, value)| (key, transform(value)))
            .collect();
    }
    map.into_iter()
        .collect::<Vec<_>>()
        .into_par_iter()
        .map(|(key, value)| (key, transform(value)))
        .collect::<Vec<_>>()
        .into_iter()
        .collect()
}

fn sort_direct_keys(map: Map<String, Value>) -> Map<String, Value> {
    sort_map(map, &lex_cmp, false)
}

fn sort_deep_keys(value: Value) -> Value {
    sort_value(value, &lex_cmp)
}

fn sort_by_priority(map: Map<String, Value>, priority: &[&str], deep: bool) -> Map<String, Value> {
    sort_map(map, &|left, right| priority_cmp(priority, left, right), deep)
}

fn sort_map(
    map: Map<String, Value>,
    compare: &dyn Fn(&str, &str) -> Ordering,
    deep: bool,
) -> Map<String, Value> {
    let mut entries: Vec<(String, Value)> = map.into_iter().collect();
    entries.sort_by(|(left, _), (right, _)| compare(left, right));
    entries
        .into_iter()
        .map(|(key, value)| (key, if deep { sort_value(value, compare) } else { value }))
        .collect()
}

/// Recursively sort the keys of every nested object with `compare`, recursing
/// through arrays without reordering their elements. Mirrors the `deep` option
/// of the `sort-keys` package pnpm uses.
fn sort_value(value: Value, compare: &dyn Fn(&str, &str) -> Ordering) -> Value {
    match value {
        Value::Object(map) => Value::Object(sort_map(map, compare, true)),
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|item| sort_value(item, compare))
                .collect(),
        ),
        other => other,
    }
}
