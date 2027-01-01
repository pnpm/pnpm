use super::{
    InstallPreview,
    redact_specifier,
};
use crate::{
    cli_args::pipelines::InstallFamilySelection,
    state::State,
};
use pnpm_package_manager::AddPreviewCatalogs;
use pnpm_package_manifest::PackageManifest;
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
    },
    sync::{
        Arc,
        Mutex,
    },
};

#[derive(Debug, Default, Clone)]
pub(crate) struct AddPreview {
    install: InstallPreview,
    edits: Arc<Mutex<Edits>>,
}

#[derive(Debug, Default, Serialize)]
pub(super) struct Edits {
    #[serde(skip)]
    proposed_catalogs: AddPreviewCatalogs,
    manifests: BTreeMap<String, Vec<Edit>>,
    catalogs: BTreeMap<String, BTreeMap<String, Option<String>>>,
}

impl Edits {
    pub(super) fn has_changes(&self) -> bool {
        !self.manifests.is_empty() || !self.catalogs.is_empty()
    }
}

#[derive(Debug, Serialize)]
struct Edit {
    path: Vec<String>,
    from: Option<Value>,
    to: Option<Value>,
}

impl AddPreview {
    pub(crate) fn take_catalogs(&self) -> AddPreviewCatalogs {
        std::mem::take(&mut self.edits.lock().expect("add preview").proposed_catalogs)
    }

    pub(crate) fn record_manifests(
        &self,
        state: &State,
        selection: Option<&InstallFamilySelection>,
    ) -> miette::Result<()> {
        for (path, manifest) in manifests(state, selection) {
            let after = manifest.written_value()?;
            let mut edits = Vec::new();
            diff(&mut edits, &mut Vec::new(), manifest.on_disk_value(), Some(&after));
            if !edits.is_empty() {
                self.edits
                    .lock()
                    .expect("add preview")
                    .manifests
                    .insert(path, edits);
            }
        }
        Ok(())
    }

    pub(crate) fn record(
        &self,
        state: &State,
        selection: Option<&InstallFamilySelection>,
        result: pnpm_package_manager::AddPreview,
    ) -> miette::Result<()> {
        self.record_manifests(state, selection)?;
        self.install.record(state, result.install);
        self.edits.lock().expect("add preview").proposed_catalogs = result.catalogs;
        Ok(())
    }

    pub(crate) fn print(&self) -> miette::Result<()> {
        let mut edits = self.edits.lock().expect("add preview");
        let mut catalogs = std::mem::take(&mut edits.proposed_catalogs).into_changes()?;
        for entries in catalogs.values_mut() {
            for value in entries.values_mut().flatten() {
                redact_specifier(value);
            }
            redact_keys(entries);
        }
        redact_keys(&mut catalogs);
        edits.catalogs = catalogs;
        self.install.print_report(Some(&edits));
        Ok(())
    }
}

fn redact_keys<Entry>(entries: &mut BTreeMap<String, Entry>) {
    if !entries
        .keys()
        .any(|key| key.contains(':'))
    {
        return;
    }
    let mut pairs: Vec<_> = std::mem::take(entries).into_iter().collect();
    for (key, _) in &mut pairs {
        redact_specifier(key);
    }
    crate::cli_args::labels::number_equal_labels(pairs.iter_mut().map(|(key, _)| key));
    entries.extend(pairs);
}

fn manifests<'a>(
    state: &'a State,
    selection: Option<&'a InstallFamilySelection>,
) -> impl Iterator<Item = (String, &'a PackageManifest)> {
    let root = state.config.workspace_dir.as_deref().unwrap_or_else(|| state.project_dir());
    let selected = selection
        .into_iter()
        .flat_map(|selection| {
            selection.projects
                .iter()
                .filter(|project| selection.selected_dirs.contains(&project.root_dir))
                .map(|project| &project.manifest)
        });
    let single = selection.is_none().then_some(&state.manifest);
    selected
        .chain(single)
        .map(|manifest| {
            (pnpm_workspace::importer_id_from_root_dir(root, manifest.path()), manifest)
        })
}

fn diff(
    edits: &mut Vec<Edit>,
    path: &mut Vec<String>,
    before: Option<&Value>,
    after: Option<&Value>,
) {
    if before == after {
        return;
    }
    if [before, after]
        .into_iter()
        .flatten()
        .any(|value| {
            value
                .as_object()
                .is_some_and(|object| !object.is_empty())
        })
        && before.is_none_or(Value::is_object)
        && after.is_none_or(Value::is_object)
    {
        let keys = [before, after]
            .into_iter()
            .flatten()
            .filter_map(Value::as_object)
            .flat_map(|object| object.keys())
            .collect::<BTreeSet<_>>();
        for key in keys {
            let mut field = key.clone();
            redact_specifier(&mut field);
            path.push(field);
            diff(
                edits,
                path,
                before.and_then(|value| value.get(key)),
                after.and_then(|value| value.get(key)),
            );
            path.pop();
        }
        return;
    }
    edits.push(Edit {
        path: path.clone(),
        from: before.cloned().map(redact),
        to: after.cloned().map(redact),
    });
}

fn redact(value: Value) -> Value {
    match value {
        Value::String(mut specifier) => {
            redact_specifier(&mut specifier);
            Value::String(specifier)
        }
        Value::Array(values) => Value::Array(values.into_iter().map(redact).collect()),
        Value::Object(object) => Value::Object(
            object
                .into_iter()
                .map(|(mut key, value)| {
                    redact_specifier(&mut key);
                    (key, redact(value))
                })
                .collect(),
        ),
        other => other,
    }
}
