use std::collections::BTreeMap;

use jiff::Timestamp;

use crate::server::upstream_packuments::CommitMark;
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
///
/// A run extends only across consecutive stored documents of the package.
/// A document that was stored but never recorded, as when its recording was
/// skipped, could have moved the tag and back, so the next observation
/// starts a new run.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::server) struct DistTagHistory {
    tags: BTreeMap<String, Vec<TagRun>>,
    #[serde(default)]
    last_commit: Option<RecordedCommit>,
}

/// The [`CommitMark`] and routing epoch of the last observation recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecordedCommit {
    process: u64,
    routing_epoch: u64,
    seq: u64,
}

/// When an observation was made, and of which stored document.
#[derive(Debug, Clone, Copy)]
pub(in crate::server) struct Sighting {
    pub(in crate::server) at: Timestamp,
    /// The stored document's commit, `None` when it is not tracked.
    pub(in crate::server) commit: Option<CommitMark>,
    /// The routing snapshot the observation was recorded under. A
    /// configuration change, such as turning caching off and back on, can
    /// let fetches pass that store nothing, so continuity does not cross one.
    pub(in crate::server) routing_epoch: u64,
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
    /// Record the dist-tags of a stored document, as `sighting` saw them. A
    /// tag the upstream no longer has is forgotten.
    pub(in crate::server) fn observe<'tags>(
        &mut self,
        tags: impl IntoIterator<Item = (&'tags str, &'tags str)>,
        sighting: Sighting,
    ) {
        let continuity =
            if self.follows(sighting) { Continuity::Continuous } else { Continuity::Broken };
        self.last_commit = sighting.commit.map(|mark| RecordedCommit {
            process: mark.process,
            routing_epoch: sighting.routing_epoch,
            seq: mark.seq,
        });
        let now = sighting.at;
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
            record_observation(runs, version, now, continuity);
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

    /// Whether the sighted document is the one last recorded or the one
    /// stored right after it, under the same routing snapshot.
    fn follows(&self, sighting: Sighting) -> bool {
        let (Some(last), Some(mark)) = (self.last_commit, sighting.commit) else {
            return false;
        };
        last.process == mark.process
            && last.routing_epoch == sighting.routing_epoch
            && (mark.seq == last.seq || mark.previous == Some(last.seq))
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

/// Whether an observation's document directly follows the last one recorded.
#[derive(Clone, Copy)]
enum Continuity {
    Continuous,
    /// A document stored in between was not recorded, or the history cannot
    /// tell.
    Broken,
}

/// Extend the last run when the observation continues it and has the same
/// target, else start a new one. A clock that went backwards never makes
/// runs overlap.
fn record_observation(runs: &mut Vec<TagRun>, version: &str, now: i64, continuity: Continuity) {
    let now = runs
        .last()
        .map_or(now, |last| now.max(last.last_seen));
    let extends = match continuity {
        Continuity::Continuous => runs
            .last()
            .is_some_and(|last| last.version == version),
        Continuity::Broken => false,
    };
    match runs.last_mut() {
        Some(last) if extends => last.last_seen = now,
        _ => {
            runs.push(TagRun { version: version.to_string(), first_seen: now, last_seen: now });
            if runs.len() > MAX_RUNS_PER_TAG {
                runs.remove(0);
            }
        }
    }
}
