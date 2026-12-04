use std::{
    collections::{
        BTreeMap,
        BTreeSet,
        HashMap,
        HashSet,
    },
    fs,
    path::Path,
};

use serde::Serialize;

use crate::{
    changelog::{
        compose_changelog_section,
        prepend_changelog_section,
    },
    error::VersioningError,
    intents::{
        ChangeIntent,
        IntentBumpType,
    },
    ledger::{
        Ledger,
        PackageConsumption,
        append_to_ledger,
        build_consumption_index,
        normalize_project_dir,
    },
    notes::{
        ComposedNotes,
        compose_release_notes,
    },
    parked_publication::{
        read_parked_publications,
        remove_parked_publication,
        write_parked_publication,
    },
    pending::{
        pending_changelog_path,
        remove_pending_changelog,
        write_pending_changelog,
    },
    plan::{
        PlannedRelease,
        ProjectRefIndex,
        ReleasePlan,
        WorkspaceProject,
        index_project_refs,
        unpublished_private_dirs_with_refs,
    },
    settings::{
        ChangelogStorage,
        VersioningSettings,
        changelog_storage,
    },
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppliedRelease {
    pub name: String,
    pub current_version: String,
    pub new_version: String,
}

/// Applies an assembled release plan: manifest version updates, changelog
/// sections, the consumed-intents ledger, and intent-file cleanup.
/// `all_intents` is every intent file currently in the workspace, used to
/// decide which files are fully consumed after this run and can be deleted.
///
/// In `registry` changelog storage the ledger alone does not authorize
/// deletion: the repository is the only copy of the prose until the release is
/// published, so an entry counts as consumed only once the registry confirms
/// its version carries the composed section. `confirmed_published` is the set
/// of `package@version` ledger keys the caller has confirmed (see
/// `read_pending_changelog` for the section it verifies against); their parked
/// section files are removed here, their prose now living in the published
/// tarball. It is ignored in `repository` storage, where the committed
/// changelog makes the ledger alone sufficient.
///
/// A private project not declared as published uses `repository` storage,
/// since no tarball can carry its prose.
///
/// `notes.registries` are the releases bound for a registry that stores
/// release notes. In `registry` storage they form one publication: their
/// parked sections are their version notes, and the publication's name and
/// note are parked beside them. A publication reaches one registry, so a
/// composed one whose members are bound for several is refused before
/// anything is written.
pub fn apply_release_plan(
    plan: &ReleasePlan,
    workspace_dir: &Path,
    projects: &[WorkspaceProject],
    all_intents: &[ChangeIntent],
    versioning: Option<&VersioningSettings>,
    confirmed_published: &HashSet<String>,
    notes: &ReleaseNotesOptions,
) -> Result<Vec<AppliedRelease>, VersioningError> {
    let refs = index_project_refs(projects, workspace_dir);
    let storage = ReleaseStorage {
        configured: changelog_storage(versioning),
        private_dirs: unpublished_private_dirs_with_refs(
            projects,
            workspace_dir,
            &refs,
            versioning,
        )?,
    };

    let notes = storage.compose_notes(plan, notes, &refs, versioning)?;
    let applied = write_new_versions(plan)?;
    for release in &plan.releases {
        let section = notes.version_notes
            .get(&release.dir)
            .cloned()
            .unwrap_or_else(|| compose_changelog_section(release));
        write_changelog_section(release, workspace_dir, storage.of(&release.dir), &section)?;
    }
    if let Some(publication) = &notes.publication {
        write_parked_publication(workspace_dir, publication)?;
    }

    let ledger = append_to_ledger(workspace_dir, &ledger_entries(plan))?;
    remove_consumed_intents(
        all_intents,
        &refs,
        versioning,
        &consumed_ledger(ledger, &storage, workspace_dir, confirmed_published)?,
    )?;

    // A confirmed release's parked section has served its purpose (its prose
    // is now in the published tarball) so collect it regardless of whether
    // the intents behind it were also collected.
    if storage.configured == ChangelogStorage::Registry {
        for key in confirmed_published {
            if let Some((name, version)) = split_ledger_key(key) {
                remove_pending_changelog(workspace_dir, name, version)?;
            }
        }
        collect_parked_publications(workspace_dir, confirmed_published)?;
    }

    Ok(applied)
}

/// The changelog storage each release uses: the configured one, except for
/// unpublished private projects, which use `repository` storage.
struct ReleaseStorage {
    configured: ChangelogStorage,
    private_dirs: HashSet<String>,
}

impl ReleaseStorage {
    fn of(&self, dir: &str) -> ChangelogStorage {
        if self.private_dirs.contains(dir) { ChangelogStorage::Repository } else { self.configured }
    }

    /// The notes of the releases in `notes.registries` that use `registry`
    /// storage.
    fn compose_notes(
        &self,
        plan: &ReleasePlan,
        notes: &ReleaseNotesOptions,
        refs: &ProjectRefIndex,
        versioning: Option<&VersioningSettings>,
    ) -> Result<ComposedNotes, VersioningError> {
        let members: HashSet<String> = notes.registries
            .keys()
            .filter(|dir| self.of(dir) == ChangelogStorage::Registry)
            .cloned()
            .collect();
        let composed =
            compose_release_notes(plan, &members, refs, versioning, notes.summary.as_deref());
        if let Some(publication) = &composed.publication {
            let registries: BTreeSet<&String> = members
                .iter()
                .filter_map(|dir| notes.registries.get(dir))
                .collect();
            if registries.len() > 1 {
                return Err(VersioningError::PublicationSeveralRegistries {
                    members: publication.members.clone(),
                    registries: registries
                        .into_iter()
                        .cloned()
                        .collect(),
                });
            }
        }
        Ok(composed)
    }
}

/// The release notes `pnpm version -r` composes for a registry that stores
/// them.
#[derive(Debug, Default)]
pub struct ReleaseNotesOptions {
    /// The registry each release bound for such a registry publishes to,
    /// by workspace-relative dir.
    pub registries: HashMap<String, String>,
    /// A summary written by hand. It goes above the composed text of the
    /// publication note, or of the version note when the publication has
    /// one member.
    pub summary: Option<String>,
}

/// A parked publication has served its purpose once every member is
/// settled: confirmed now, since the confirmation covers the publication
/// note, or by an earlier run that already collected its parked section
/// and so cannot confirm it again.
fn collect_parked_publications(
    workspace_dir: &Path,
    confirmed_published: &HashSet<String>,
) -> Result<(), VersioningError> {
    let settled = |member: &String| {
        confirmed_published.contains(member)
            || member
                .rsplit_once('@')
                .is_some_and(|(name, version)| {
                    !pending_changelog_path(workspace_dir, name, version).exists()
                })
    };
    for publication in read_parked_publications(workspace_dir)? {
        if publication.members.iter().all(settled) {
            remove_parked_publication(workspace_dir, &publication)?;
        }
    }
    Ok(())
}

/// Stamp every released manifest with its new version.
fn write_new_versions(plan: &ReleasePlan) -> Result<Vec<AppliedRelease>, VersioningError> {
    let versions = plan.releases
        .iter()
        .map(|release| (release.name.as_str(), release.version.next.as_str()))
        .collect();
    let mut applied = Vec::with_capacity(plan.releases.len());
    for release in &plan.releases {
        let manifest_path = pnpm_package_manifest::project_manifest_path(&release.root_dir);
        let mut manifest = pnpm_package_manifest::PackageManifest::from_path(manifest_path)
            .map_err(VersioningError::Manifest)?;
        manifest.value_mut()["version"] = serde_json::Value::String(release.version.next.clone());
        update_dependency_ranges(manifest.value_mut(), &versions);
        manifest.save().map_err(VersioningError::Manifest)?;
        applied.push(AppliedRelease {
            name: release.name.clone(),
            current_version: release.version.current.clone(),
            new_version: release.version.next.clone(),
        });
    }
    Ok(applied)
}

fn update_dependency_ranges(manifest: &mut serde_json::Value, versions: &HashMap<&str, &str>) {
    for field in ["dependencies", "optionalDependencies", "peerDependencies"] {
        let Some(entries) = manifest.get_mut(field).and_then(serde_json::Value::as_object_mut)
        else {
            continue;
        };
        for (alias, value) in entries {
            if let Some(updated) = value
                .as_str()
                .and_then(|spec| crate::plan::updated_workspace_spec(alias, spec, versions))
            {
                *value = updated.into();
            }
        }
    }
}

/// In `repository` storage the section is committed to CHANGELOG.md now. In
/// `registry` storage nothing is committed to the package; the section is
/// parked until publish, when it is packed into the tarball.
fn write_changelog_section(
    release: &PlannedRelease,
    workspace_dir: &Path,
    storage: ChangelogStorage,
    section: &str,
) -> Result<(), VersioningError> {
    match storage {
        ChangelogStorage::Repository => {
            prepend_changelog_section(&release.root_dir, &release.name, section)
        }
        ChangelogStorage::Registry => {
            write_pending_changelog(workspace_dir, &release.name, &release.version.next, section)
        }
    }
}

/// The ledger entries this run adds: one per release that consumed intents,
/// naming the intent ids it carried.
fn ledger_entries(plan: &ReleasePlan) -> BTreeMap<String, (String, Vec<String>)> {
    let mut entries = BTreeMap::new();
    for release in &plan.releases {
        if release.intents.is_empty() {
            continue;
        }
        let mut ids: Vec<String> = release.intents
            .iter()
            .map(|intent| intent.id.clone())
            .collect();
        ids.sort();
        entries.insert(
            format!("{}@{}", release.name, release.version.next),
            (release.dir.clone(), ids),
        );
    }
    entries
}

/// In `registry` storage an entry counts as consumed once it is confirmed
/// (see the function contract) or has no parked section. A registry release
/// always parks one, and only confirmation removes it, so a missing section
/// means a confirmed and collected release, or one committed under
/// `repository` storage before the project's storage changed.
fn consumed_ledger(
    ledger: Ledger,
    storage: &ReleaseStorage,
    workspace_dir: &Path,
    confirmed_published: &HashSet<String>,
) -> Result<Ledger, VersioningError> {
    let mut consumed = Ledger::new();
    for (key, entry) in ledger {
        let entry_storage = entry
            .dir()
            .map(|dir| storage.of(&normalize_project_dir(dir)))
            .unwrap_or(storage.configured);
        let is_consumed = entry_storage == ChangelogStorage::Repository
            || confirmed_published.contains(&key)
            || !is_section_parked(workspace_dir, &key)?;
        if is_consumed {
            consumed.insert(key, entry);
        }
    }
    Ok(consumed)
}

fn is_section_parked(workspace_dir: &Path, ledger_key: &str) -> Result<bool, VersioningError> {
    // A key without a version names no section to look for; keep its intents.
    let Some((name, version)) = split_ledger_key(ledger_key) else {
        return Ok(true);
    };
    let path = pending_changelog_path(workspace_dir, name, version);
    path.try_exists()
        .map_err(|source| VersioningError::Read { path, source })
}

/// Delete every intent file whose work is fully released.
fn remove_consumed_intents(
    all_intents: &[ChangeIntent],
    refs: &ProjectRefIndex,
    versioning: Option<&VersioningSettings>,
    consumed_ledger: &Ledger,
) -> Result<(), VersioningError> {
    let consumption = build_consumption_index(consumed_ledger, |name| refs.name_to_dirs(name))?;
    let mut lane_dirs: HashSet<String> = HashSet::new();
    for reference in versioning
        .map(|settings| settings.lanes.keys())
        .into_iter()
        .flatten()
    {
        lane_dirs.extend(refs.ref_to_dirs(reference));
    }

    for intent in all_intents {
        let deletable = intent.releases
            .iter()
            .all(|(reference, bump_type)| {
                is_release_consumed(intent, reference, *bump_type, refs, &consumption, &lane_dirs)
            });
        if deletable {
            fs::remove_file(&intent.file_path)
                .map_err(|source| VersioningError::Remove {
                    path: intent.file_path.clone(),
                    source,
                })?;
        }
    }
    Ok(())
}

/// Whether one of an intent's releases no longer needs the intent file.
///
/// A project needs a consumed ledger entry for the intent, with one
/// exemption: while a project is still on a lane, entries against prerelease
/// versions alone keep the file alive; its prose is still needed to compose
/// the stable changelog section at graduation. Declined (`none`) entries
/// demand no release and never block deletion. References here were already
/// validated by the plan assembly, so an unresolvable one just keeps its file
/// around.
fn is_release_consumed(
    intent: &ChangeIntent,
    reference: &str,
    bump_type: IntentBumpType,
    refs: &ProjectRefIndex,
    consumption: &HashMap<String, PackageConsumption>,
    lane_dirs: &HashSet<String>,
) -> bool {
    if bump_type == IntentBumpType::None {
        return true;
    }
    let dirs = refs.ref_to_dirs(reference);
    let [dir] = dirs.as_slice() else {
        return false;
    };
    let empty = PackageConsumption::default();
    let consumed = consumption.get(dir).unwrap_or(&empty);
    consumed.all_ids.contains(&intent.id)
        && !(lane_dirs.contains(dir) && consumed.prerelease_only_ids.contains(&intent.id))
}

/// Splits a `package@version` ledger key. The leading `@` of a scoped name is
/// not a separator, so the split is on the last `@` and a key that is all name
/// (index 0 or absent) yields `None`.
fn split_ledger_key(key: &str) -> Option<(&str, &str)> {
    let at = key.rfind('@')?;
    if at == 0 {
        return None;
    }
    Some((&key[..at], &key[at + 1..]))
}

#[cfg(test)]
mod tests;
