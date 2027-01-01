use std::collections::BTreeMap;

/// Number colliding labels in key order without overwriting a literal numbered label.
pub(super) fn number_equal_labels<'a>(labels: impl Iterator<Item = &'a mut String>) {
    let labels: Vec<_> = labels.collect();
    let mut counts = BTreeMap::<String, usize>::new();
    for label in &labels {
        *counts.entry((*label).clone()).or_default() += 1;
    }
    let mut seen = BTreeMap::<String, usize>::new();
    for label in labels {
        if counts[label.as_str()] <= 1 {
            continue;
        }
        let position = seen.entry(label.clone()).or_default();
        loop {
            *position += 1;
            let candidate = format!("{label} ({position})");
            if !counts.contains_key(&candidate) {
                *label = candidate;
                break;
            }
        }
    }
}
