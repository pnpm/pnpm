use std::collections::BTreeMap;

use jiff::Timestamp;
use serde::{
    Deserialize,
    Serialize,
};

/// Tags recorded per package. A package with more tags records the first
/// ones in name order.
const MAX_TAGS: usize = 64;

/// Runs kept per tag, newest last.
const MAX_RUNS_PER_TAG: usize = 16;

/// Longest tag name or version recorded. Upstream strings past it are not
/// recorded, so the history of one package stays a few hundred kilobytes at
/// most.
const MAX_FIELD_BYTES: usize = 128;

/// What an upstream's dist-tags pointed to each time pnpr fetched the
/// package, kept as runs of observations of one target.
///
/// A run says the tag pointed to its version at every instant from its
/// first to its last observation. Between two runs the history knows
/// nothing, so [`Self::target_at`] answers only inside a run.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(in crate::server) struct DistTagHistory {
    tags: BTreeMap<String, Vec<TagRun>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TagRun {
    version: String,
    /// Unix milliseconds.
    first_seen: i64,
    /// Unix milliseconds.
    last_seen: i64,
}

impl DistTagHistory {
    /// Record the dist-tags an upstream answered with at `now`. A tag the
    /// upstream no longer has is forgotten.
    pub(in crate::server) fn observe<'tags>(
        &mut self,
        tags: impl IntoIterator<Item = (&'tags str, &'tags str)>,
        now: Timestamp,
    ) {
        let mut current: BTreeMap<&str, &str> = tags
            .into_iter()
            .filter(|(tag, version)| {
                tag.len() <= MAX_FIELD_BYTES && version.len() <= MAX_FIELD_BYTES
            })
            .collect();
        while current.len() > MAX_TAGS {
            current.pop_last();
        }
        self.tags.retain(|tag, _| current.contains_key(tag.as_str()));
        let now = now.as_millisecond();
        for (tag, version) in current {
            let runs = self.tags.entry(tag.to_string()).or_default();
            record_observation(runs, version, now);
        }
    }

    /// The version `tag` pointed to at `instant`, when an observed run
    /// spans it. Where two runs meet at `instant`, the newer one answers.
    pub(in crate::server) fn target_at(&self, tag: &str, instant: Timestamp) -> Option<&str> {
        let instant = instant.as_millisecond();
        self.tags
            .get(tag)?
            .iter()
            .rev()
            .find(|run| run.first_seen <= instant && instant <= run.last_seen)
            .map(|run| run.version.as_str())
    }

    /// The instants at which [`Self::target_at`] for `tag` can change its
    /// answer.
    pub(in crate::server) fn boundaries(&self, tag: &str) -> impl Iterator<Item = Timestamp> {
        self.tags
            .get(tag)
            .into_iter()
            .flatten()
            .flat_map(|run| [run.first_seen, run.last_seen.saturating_add(1)])
            .map(Timestamp::from_millisecond)
            .filter_map(Result::ok)
    }
}

/// Extend the last run when it has the same target, else start a new one. A
/// clock that went backwards never makes runs overlap.
fn record_observation(runs: &mut Vec<TagRun>, version: &str, now: i64) {
    let now = runs
        .last()
        .map_or(now, |last| now.max(last.last_seen));
    match runs.last_mut() {
        Some(last) if last.version == version => last.last_seen = now,
        _ => {
            runs.push(TagRun { version: version.to_string(), first_seen: now, last_seen: now });
            if runs.len() > MAX_RUNS_PER_TAG {
                runs.remove(0);
            }
        }
    }
}
