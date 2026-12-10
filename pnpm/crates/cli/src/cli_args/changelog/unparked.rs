use std::{
    collections::{
        HashMap,
        HashSet,
    },
    path::Path,
};

/// A ledger entry with no parked section that names an existing intent file.
pub(super) struct UnparkedRelease {
    pub name: String,
    pub version: String,
    /// The changelog entries of its existing intent files that have a
    /// summary, with the line endings of the published text they are
    /// matched against.
    pub entries: Vec<String>,
}

pub(super) fn unparked_releases_of_pending_intents(
    workspace_dir: &Path,
    ledger: &pnpm_versioning::Ledger,
    parked: &[(String, String)],
) -> miette::Result<Vec<UnparkedRelease>> {
    let summaries: HashMap<String, String> = pnpm_versioning::read_change_intents(workspace_dir)?
        .into_iter()
        .map(|intent| (intent.id, intent.summary))
        .collect();
    let parked_keys: HashSet<String> = parked
        .iter()
        .map(|(name, version)| format!("{name}@{version}"))
        .collect();
    Ok(ledger
        .iter()
        .filter(|(key, _)| !parked_keys.contains(key.as_str()))
        .filter(|(_, entry)| {
            entry
                .intent_ids()
                .iter()
                .any(|id| summaries.contains_key(id))
        })
        .filter_map(|(key, entry)| {
            let (name, version) = split_release_key(key)?;
            let entries = entry
                .intent_ids()
                .iter()
                .filter_map(|id| summaries.get(id))
                .filter(|summary| !summary.trim().is_empty())
                .map(|summary| {
                    let entry = pnpm_versioning::format_list_item(summary);
                    pnpm_release_notes::normalize_line_endings(&entry).trim_end().to_owned()
                })
                .collect();
            Some(UnparkedRelease { name, version, entries })
        })
        .collect())
}

/// Splits `name@version` on its last `@`, so a scoped name keeps its own.
fn split_release_key(key: &str) -> Option<(String, String)> {
    let (name, version) = key.rsplit_once('@')?;
    (!name.is_empty() && !version.is_empty()).then(|| (name.to_owned(), version.to_owned()))
}
