//! Recording what an upstream's dist-tags point to, for [`DistTagHistory`].

use std::{
    collections::BTreeMap,
    sync::Arc,
};

use jiff::Timestamp;
use serde_json::Value;

use crate::server::upstream_packuments::Currency;

use super::{
    super::{
        AppState,
        upstream_packuments::lock_upstream_package,
    },
    DistTagHistory,
    Sighting,
    upstream_policy,
};
use pnpr_error::RegistryError;
use pnpr_package_name::CanonicalPackageName;

/// Record, in the background, the dist-tags of a packument just fetched from
/// `upstream` into the history cached in `namespace`. The fetch's waiters do
/// not wait for it. A recording that would exceed
/// [`history_recordings`](crate::server::package_responses::processing::PackumentProcessing::history_recordings)
/// is skipped. A skipped or failed recording leaves the history with a gap,
/// which the shared rule covers.
pub(in crate::server) fn record_dist_tags(
    state: &AppState,
    (upstream, namespace): (&str, &str),
    name: &CanonicalPackageName,
    (packument, fetch_seq): (&[u8], u64),
) {
    if upstream_policy(state, upstream).is_none() {
        return;
    }
    let recordings = Arc::clone(&state.inner.packuments.history_recordings);
    let Ok(slot) = recordings.try_acquire_owned() else {
        return;
    };
    let observation = Observation {
        namespace: namespace.to_owned(),
        name: name.clone(),
        packument: packument.to_vec(),
        fetch_seq,
        at: Timestamp::now(),
        routing_epoch: state.routing().epoch,
    };
    let state = state.clone();
    tokio::spawn(async move {
        if let Err(err) = observation.record(&state).await {
            tracing::warn!(error = %err.log_message(), "could not record dist-tag history");
        }
        drop(slot);
    });
}

/// A packument fetched by fetch `fetch_seq` at `at`, under routing snapshot
/// `routing_epoch`.
struct Observation {
    namespace: String,
    name: CanonicalPackageName,
    packument: Vec<u8>,
    fetch_seq: u64,
    at: Timestamp,
    routing_epoch: u64,
}

impl Observation {
    async fn record(self, state: &AppState) -> Result<(), RegistryError> {
        let Self {
            namespace,
            name,
            packument,
            fetch_seq,
            at,
            routing_epoch,
        } = self;
        let tags = state.inner.packuments.workers.run(move || dist_tags_of(&packument)).await??;
        let _guard = lock_upstream_package(state, &namespace, &name).await;
        // Only the document this fetch stored, while it is still the latest,
        // is known to carry these tags. A fetch overtaken by a later store, one
        // whose commit is no longer tracked, and a `304` that confirmed a
        // document another fetch stored are all skipped.
        let writes = &state.inner.proxy.packument_writes;
        let Currency::Current(Some(mark)) = writes.currency(namespace.clone(), &name, fetch_seq)
        else {
            return Ok(());
        };
        if mark.seq != fetch_seq {
            return Ok(());
        }
        let sighting = Sighting { at, commit: Some(mark), routing_epoch };
        append_to_history(state, (&namespace, &name), &tags, sighting).await
    }
}

/// Add an observation of `tags`, as `sighting` saw them, to the stored
/// history. The caller holds the package lock.
async fn append_to_history(
    state: &AppState,
    (namespace, name): (&str, &CanonicalPackageName),
    tags: &BTreeMap<String, String>,
    sighting: Sighting,
) -> Result<(), RegistryError> {
    let storage = &state.inner.storage;
    let stored = storage.read_dist_tag_history(namespace, name).await?;
    let mut history: DistTagHistory = stored
        .as_deref()
        .map(serde_json::from_slice)
        .and_then(Result::ok)
        .unwrap_or_default();
    history.observe(
        tags.iter()
            .map(|(tag, version)| (tag.as_str(), version.as_str())),
        sighting,
    );
    storage.write_dist_tag_history(namespace, name, &serde_json::to_vec(&history)?).await
}

/// The string-valued dist-tags of a packument.
fn dist_tags_of(packument: &[u8]) -> Result<BTreeMap<String, String>, RegistryError> {
    #[derive(serde::Deserialize)]
    struct DistTags {
        #[serde(default, rename = "dist-tags")]
        dist_tags: BTreeMap<String, Value>,
    }
    let parsed: DistTags = serde_json::from_slice(packument)?;
    Ok(parsed.dist_tags
        .into_iter()
        .filter_map(|(tag, version)| Some((tag, version.as_str()?.to_string())))
        .collect())
}
