use yaml_serde::{
    Mapping,
    Value,
};

/// Merge the local sources into the root manifest's settings.
///
/// Ownership is already checked, so the only key two sources can share is
/// `catalogs`, whose catalogs each source owns separately.
pub(super) fn merge(mut merged: Mapping, fragments: impl IntoIterator<Item = Mapping>) -> Mapping {
    for fragment in fragments {
        for (key, value) in fragment {
            merge_entry(&mut merged, key, value);
        }
    }
    merged
}

fn merge_entry(merged: &mut Mapping, key: Value, value: Value) {
    let Some(Value::Mapping(existing)) = merged.get_mut(&key) else {
        merged.insert(key, value);
        return;
    };
    if let Value::Mapping(catalogs) = value {
        existing.extend(catalogs);
    }
}

/// Merge config dependency sources into `merged` (local/root settings).
///
/// For `patchedDependencies`, existing local/root entries take precedence
/// over package entries for the same key, and per-source `unused` policies
/// are preserved on individual entries when needed.
pub(super) fn merge_packages(
    mut merged: Mapping,
    fragments: impl IntoIterator<Item = Mapping>,
) -> Mapping {
    for fragment in fragments {
        for (key, value) in fragment {
            if key.as_str() == Some("patchedDependencies") {
                merge_patched_dependencies(&mut merged, key, value);
            } else {
                merge_entry(&mut merged, key, value);
            }
        }
    }
    merged
}

#[derive(Clone, Copy)]
enum MergeConflictMode {
    Overwrite,
    KeepExisting,
}

#[derive(Clone, Copy)]
enum SectionWrapMode {
    PreserveSection,
    FlattenIfPlain,
}

fn merge_patched_dependencies(merged: &mut Mapping, key: Value, incoming: Value) {
    if incoming.is_null() {
        return;
    }
    let Some(incoming_map) = incoming.as_mapping() else {
        if merged.get(&key).is_none_or(Value::is_null) {
            merged.insert(key, incoming);
        }
        return;
    };
    let incoming_mode = section_wrap_mode(incoming_map);
    let (incoming_unused, incoming_rules) = split_patched_dependencies(incoming_map);
    match merged.get_mut(&key) {
        None => {
            let scoped_rules = scoped_patch_rules(incoming_rules, incoming_unused.as_ref());
            merged.insert(key, wrap_patch_rules(scoped_rules, None, incoming_mode));
        }
        Some(existing) if existing.is_null() => {
            let scoped_rules = scoped_patch_rules(incoming_rules, incoming_unused.as_ref());
            *existing = wrap_patch_rules(scoped_rules, None, incoming_mode);
        }
        Some(existing) => merge_existing_patched_dependencies(
            existing,
            incoming_mode,
            incoming_unused.as_ref(),
            incoming_rules,
        ),
    }
}

fn section_wrap_mode(map: &Mapping) -> SectionWrapMode {
    if is_patched_dependencies_section(map) {
        SectionWrapMode::PreserveSection
    } else {
        SectionWrapMode::FlattenIfPlain
    }
}

fn merge_existing_patched_dependencies(
    existing: &mut Value,
    incoming_mode: SectionWrapMode,
    incoming_unused: Option<&Value>,
    incoming_rules: Mapping,
) {
    let Some(existing_map) = existing.as_mapping_mut() else {
        return;
    };
    let wrap_mode = if matches!(incoming_mode, SectionWrapMode::PreserveSection)
        || is_patched_dependencies_section(existing_map)
    {
        SectionWrapMode::PreserveSection
    } else {
        SectionWrapMode::FlattenIfPlain
    };
    let (existing_unused, existing_rules) = split_patched_dependencies(existing_map);
    let mut combined_rules = scoped_patch_rules(existing_rules, existing_unused.as_ref());
    insert_patch_rules(
        &mut combined_rules,
        incoming_rules,
        incoming_unused,
        MergeConflictMode::KeepExisting,
    );
    *existing = wrap_patch_rules(combined_rules, existing_unused, wrap_mode);
}

fn wrap_patch_rules(rules: Mapping, unused: Option<Value>, mode: SectionWrapMode) -> Value {
    if unused.is_some()
        || (matches!(mode, SectionWrapMode::PreserveSection)
            && rules.get("rules").is_some_and(Value::is_mapping))
        || is_patched_dependencies_section(&rules)
    {
        let mut section = Mapping::new();
        section.insert(Value::String("rules".to_string()), Value::Mapping(rules));
        if let Some(unused) = unused {
            section.insert(Value::String("unused".to_string()), unused);
        }
        Value::Mapping(section)
    } else {
        Value::Mapping(rules)
    }
}

fn scoped_patch_rules(rules: Mapping, unused: Option<&Value>) -> Mapping {
    let mut scoped = Mapping::new();
    insert_patch_rules(&mut scoped, rules, unused, MergeConflictMode::Overwrite);
    scoped
}

fn insert_patch_rules(
    target: &mut Mapping,
    rules: Mapping,
    unused: Option<&Value>,
    conflict_mode: MergeConflictMode,
) {
    for (patch_key, mut entry) in rules {
        if matches!(conflict_mode, MergeConflictMode::KeepExisting)
            && target.contains_key(&patch_key)
        {
            continue;
        }
        if let Some(policy) = unused {
            attach_unused_policy(&mut entry, policy);
        }
        target.insert(patch_key, entry);
    }
}

fn is_unused_policy(value: &Value) -> bool {
    matches!(value.as_str(), Some("error" | "warn" | "ignore"))
}

fn is_optional_unused_policy(value: &Value) -> bool {
    value.is_null() || is_unused_policy(value)
}

fn is_detailed_patch_map(map: &Mapping) -> bool {
    map.get("path").is_some_and(Value::is_string)
        && map
            .get("fixes")
            .is_none_or(|val| val.is_null() || val.is_sequence())
        && map.get("unused").is_none_or(is_optional_unused_policy)
        && map
            .keys()
            .all(|key| matches!(key.as_str(), Some("path" | "fixes" | "unused")))
}

/// Whether `map` represents a structured `{ rules, unused? }`
/// `patchedDependencies` section rather than a flat package map.
pub(super) fn is_patched_dependencies_section(map: &Mapping) -> bool {
    let only_section_keys = map
        .keys()
        .all(|key| matches!(key.as_str(), Some("rules" | "unused")));
    let unused_is_policy = map.get("unused").is_some_and(is_unused_policy);
    let valid_unused = map.get("unused").is_none_or(is_optional_unused_policy);
    if !only_section_keys || !valid_unused {
        return false;
    }
    if let Some(rules) = map.get("rules").and_then(Value::as_mapping) {
        return unused_is_policy
            || rules
                .values()
                .all(|value| {
                    value.is_string() || value.as_mapping().is_some_and(is_detailed_patch_map)
                });
    }
    map.get("rules").is_none() && unused_is_policy
}

fn split_patched_dependencies(map: &Mapping) -> (Option<Value>, Mapping) {
    if is_patched_dependencies_section(map) {
        let unused = map
            .get("unused")
            .filter(|val| !val.is_null())
            .cloned();
        let rules = map
            .get("rules")
            .and_then(Value::as_mapping)
            .cloned()
            .unwrap_or_default();
        return (unused, rules);
    }
    (None, map.clone())
}

fn attach_unused_policy(entry: &mut Value, policy: &Value) {
    match entry {
        Value::String(path) => {
            let mut map = Mapping::new();
            map.insert(Value::String("path".to_string()), Value::String(path.clone()));
            map.insert(Value::String("unused".to_string()), policy.clone());
            *entry = Value::Mapping(map);
        }
        Value::Mapping(map) => {
            let unused_key = Value::String("unused".to_string());
            if map.get(&unused_key).is_none_or(Value::is_null) {
                map.insert(unused_key, policy.clone());
            }
        }
        _ => {}
    }
}

pub(super) fn render(merged: Mapping) -> String {
    yaml_serde::to_string(&Value::Mapping(merged)).expect("a parsed YAML document serializes")
}
