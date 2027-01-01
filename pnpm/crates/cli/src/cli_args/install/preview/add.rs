use super::{
    InstallPreview,
    redact_specifier,
};
use crate::{
    cli_args::pipelines::InstallFamilySelection,
    state::State,
};
use pnpm_catalogs_types::Catalogs;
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
    before: BTreeMap<String, Value>,
    manifests: BTreeMap<String, Vec<Edit>>,
    catalogs: Catalogs,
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
    pub(crate) fn capture(
        &self,
        state: &State,
        selection: Option<&InstallFamilySelection>,
    ) -> miette::Result<()> {
        for (path, manifest) in manifests(state, selection) {
            let before = manifest.written_value()?;
            self.edits
                .lock()
                .expect("add preview")
                .before
                .insert(path, before);
        }
        Ok(())
    }

    pub(crate) fn record_manifests(
        &self,
        state: &State,
        selection: Option<&InstallFamilySelection>,
    ) -> miette::Result<()> {
        for (path, manifest) in manifests(state, selection) {
            let before = self.edits
                .lock()
                .expect("add preview")
                .before
                .remove(&path)
                .expect("captured manifest");
            let after = manifest.written_value()?;
            let mut edits = Vec::new();
            diff(&mut edits, &mut Vec::new(), Some(&before), Some(&after));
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
        let mut edits = self.edits.lock().expect("add preview");
        for (name, catalog) in result.catalogs {
            let entries = edits.catalogs.entry(name).or_default();
            for (alias, mut value) in catalog {
                redact_specifier(&mut value);
                if entries
                    .get(&alias)
                    .is_some_and(|existing| existing != &value)
                {
                    miette::bail!("Conflicting proposed catalog entries for {alias}");
                }
                entries.insert(alias, value);
            }
        }
        Ok(())
    }

    pub(crate) fn print(&self) {
        self.install.print_report(Some(&self.edits.lock().expect("add preview")));
    }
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
    if before.or(after).is_some_and(Value::is_object)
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
            path.push(key.clone());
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
                .map(|(key, value)| (key, redact(value)))
                .collect(),
        ),
        other => other,
    }
}
