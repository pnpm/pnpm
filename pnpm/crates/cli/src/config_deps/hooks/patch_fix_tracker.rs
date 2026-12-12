use super::{
    HashMap,
    Value,
};
use std::collections::HashSet;

pub(super) struct PatchFixHookTracker {
    prev_paths: HashMap<String, String>,
    cleared: HashSet<String>,
}

impl PatchFixHookTracker {
    pub(super) fn new(initial: &Value) -> Self {
        let prev_paths = Self::extract_rules(initial)
            .into_iter()
            .filter_map(|(k, v)| Self::entry_path(v).map(|path| (k, path.to_string())))
            .collect();
        Self { prev_paths, cleared: HashSet::new() }
    }

    pub(super) fn observe(&mut self, current: &Value) {
        let rules = Self::extract_rules(current);
        self.observe_removed_or_changed(&rules);
        self.prev_paths = self.observe_fixes(&rules);
    }

    fn observe_removed_or_changed(&mut self, rules: &HashMap<String, &Value>) {
        for (key, prev_path) in &self.prev_paths {
            let next_path = rules.get(key.as_str()).and_then(|v| Self::entry_path(v));
            if next_path != Some(prev_path.as_str()) {
                self.cleared.insert(key.clone());
            }
        }
    }

    fn observe_fixes(&mut self, rules: &HashMap<String, &Value>) -> HashMap<String, String> {
        let mut next_paths = HashMap::with_capacity(rules.len());
        for (key, val) in rules {
            if let Some(path) = Self::entry_path(val) {
                next_paths.insert(key.clone(), path.to_string());
            }
            if let Some(fixes) = val.get("fixes").and_then(Value::as_array) {
                if fixes.is_empty() {
                    self.cleared.insert(key.clone());
                } else {
                    self.cleared.remove(key.as_str());
                }
            }
        }
        next_paths
    }

    pub(super) fn apply_cleared(&self, current: &mut Value) {
        if self.cleared.is_empty() {
            return;
        }
        let Some(patched) = current.get_mut("patchedDependencies").and_then(Value::as_object_mut)
        else {
            return;
        };
        let rules = if Self::is_section(patched) {
            patched.get_mut("rules").and_then(Value::as_object_mut)
        } else {
            Some(patched)
        };
        let Some(rules) = rules else {
            return;
        };
        for key in &self.cleared {
            if let Some(entry) = rules.get_mut(key) {
                Self::mark_fixes_cleared(entry);
            }
        }
    }

    fn mark_fixes_cleared(entry: &mut Value) {
        match entry {
            Value::String(path) => {
                let mut map = serde_json::Map::new();
                map.insert("path".to_string(), Value::String(path.clone()));
                map.insert("fixes".to_string(), Value::Array(Vec::new()));
                *entry = Value::Object(map);
            }
            Value::Object(map) if map.get("fixes").is_none_or(Value::is_null) => {
                map.insert("fixes".to_string(), Value::Array(Vec::new()));
            }
            _ => {}
        }
    }

    fn is_section(patched: &serde_json::Map<String, Value>) -> bool {
        patched
            .get("rules")
            .is_some_and(|rules| {
                rules.is_object() && !rules.get("path").is_some_and(Value::is_string)
            })
            && patched
                .keys()
                .all(|k| k == "rules" || k == "unused")
    }

    fn extract_rules(value: &Value) -> HashMap<String, &Value> {
        let Some(patched) = value.get("patchedDependencies").and_then(Value::as_object) else {
            return HashMap::new();
        };
        if Self::is_section(patched) {
            let Some(rules) = patched.get("rules").and_then(Value::as_object) else {
                return HashMap::new();
            };
            return rules
                .iter()
                .map(|(k, v)| (k.clone(), v))
                .collect();
        }
        patched
            .iter()
            .filter(|(k, v)| k.as_str() != "unused" || !v.is_string())
            .map(|(k, v)| (k.clone(), v))
            .collect()
    }

    fn entry_path(entry: &Value) -> Option<&str> {
        entry
            .as_str()
            .or_else(|| entry.get("path").and_then(Value::as_str))
    }
}

#[cfg(test)]
mod tests;
