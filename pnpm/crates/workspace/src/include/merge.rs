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

fn merge_patched_dependencies(merged: &mut Mapping, key: Value, incoming: Value) {
    let Some(existing) = merged.get_mut(&key) else {
        merged.insert(key, incoming);
        return;
    };
    let (Some(existing_map), Some(incoming_map)) =
        (existing.as_mapping_mut(), incoming.as_mapping())
    else {
        return;
    };
    let (existing_unused, existing_rules) = split_patched_dependencies(existing_map);
    let (incoming_unused, incoming_rules) = split_patched_dependencies(incoming_map);

    let mut combined_rules = Mapping::new();
    insert_patch_rules(&mut combined_rules, existing_rules, existing_unused.as_ref(), false);
    insert_patch_rules(&mut combined_rules, incoming_rules, incoming_unused.as_ref(), true);

    if let Some(unused) = existing_unused {
        let mut section = Mapping::new();
        section.insert(Value::String("rules".to_string()), Value::Mapping(combined_rules));
        section.insert(Value::String("unused".to_string()), unused);
        *existing = Value::Mapping(section);
    } else {
        *existing = Value::Mapping(combined_rules);
    }
}

fn insert_patch_rules(
    target: &mut Mapping,
    rules: Mapping,
    unused: Option<&Value>,
    skip_existing: bool,
) {
    for (patch_key, mut entry) in rules {
        if skip_existing && target.contains_key(&patch_key) {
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

fn is_detailed_patch_map(map: &Mapping) -> bool {
    map.get("path").is_some_and(Value::is_string)
        && map
            .keys()
            .all(|key| matches!(key.as_str(), Some("path" | "fixes" | "unused")))
}

fn split_patched_dependencies(map: &Mapping) -> (Option<Value>, Mapping) {
    let only_section_keys = map
        .keys()
        .all(|key| matches!(key.as_str(), Some("rules" | "unused")));
    let unused = map.get("unused").filter(|val| is_unused_policy(val));
    let valid_unused = map.get("unused").is_none_or(is_unused_policy);
    if only_section_keys && valid_unused {
        if let Some(rules) = map.get("rules").and_then(Value::as_mapping)
            && (unused.is_some() || !is_detailed_patch_map(rules))
        {
            return (unused.cloned(), rules.clone());
        }
        if map.get("rules").is_none() && unused.is_some() {
            return (unused.cloned(), Mapping::new());
        }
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
            map.entry(Value::String("unused".to_string()))
                .or_insert_with(|| policy.clone());
        }
        _ => {}
    }
}

pub(super) fn render(merged: Mapping) -> String {
    yaml_serde::to_string(&Value::Mapping(merged)).expect("a parsed YAML document serializes")
}
