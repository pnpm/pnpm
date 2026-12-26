use super::{
    MissingPeerIssue,
    ranges::intersect_multiple_ranges,
};
use std::collections::{
    BTreeMap,
    HashSet,
};

pub(super) fn merge_missing_peers(
    missing: &BTreeMap<String, Vec<MissingPeerIssue>>,
) -> MergeResult {
    let mut conflicts = Vec::new();
    let mut intersections = BTreeMap::new();

    for (peer_name, issues) in missing {
        if issues.iter().all(|issue| issue.optional) {
            continue;
        }
        if issues.len() == 1 {
            intersections.insert(peer_name.clone(), issues[0].wanted_range.clone());
            continue;
        }
        let mut seen: HashSet<&str> = HashSet::new();
        let unique_ranges: Vec<String> = issues
            .iter()
            .map(|issue| issue.wanted_range.as_str())
            .filter(|range| seen.insert(range))
            .map(str::to_string)
            .collect();
        if unique_ranges.len() == 1 {
            intersections.insert(peer_name.clone(), issues[0].wanted_range.clone());
            continue;
        }
        if let Some(intersection_str) = intersect_multiple_ranges(&unique_ranges) {
            intersections.insert(peer_name.clone(), intersection_str);
        } else {
            conflicts.push(peer_name.clone());
        }
    }

    MergeResult { conflicts, intersections }
}

pub(super) struct MergeResult {
    pub(super) conflicts: Vec<String>,
    pub(super) intersections: BTreeMap<String, String>,
}
