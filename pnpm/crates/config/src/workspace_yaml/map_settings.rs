use super::{
    PatchedDependenciesSetting,
    PatchedDependencySpec,
    WorkspaceSettings,
};
use indexmap::IndexMap;
use pnpm_patching_config::UnusedPatchPolicy;
use pnpm_workspace::map_settings::{
    CatalogPolicy,
    DefaultCatalog,
    MapSetting,
    NamedCatalog,
    Rules,
    WarningPolicy,
};
use serde_json::{
    Map,
    Value,
};

fn warn_unused<MapType>(rules: Option<&Rules<MapType>>) -> Option<bool> {
    rules
        .and_then(MapSetting::section)
        .and_then(|section| section.unused)
        .map(|mode| mode == WarningPolicy::Warn)
}

impl WorkspaceSettings {
    /// `Some(true)` when one of these catalogs prunes, `None` otherwise. A
    /// source may hold only some of the catalogs, such as an `updateConfig`
    /// hook's or a config dependency's, so it cannot turn off the pruning
    /// another catalog asks for. The manifest writer prunes only the catalogs
    /// whose own policy says so.
    fn prunes_a_catalog(&self) -> Option<bool> {
        let named = self.catalogs.iter().flat_map(IndexMap::values);
        (self.catalog.iter().any(CatalogPolicy::prunes_unused)
            || named.clone().any(CatalogPolicy::prunes_unused))
        .then_some(true)
    }

    /// Move `catalog.mode` and `catalog.defaultSaveTarget` to `catalogMode`
    /// and `saveCatalogName`, the keys the environment overrides, and keep the
    /// `unused` policies in place.
    pub(super) fn lift_catalog_options(&mut self) {
        if let Some(DefaultCatalog::Section(section)) = &mut self.catalog {
            super::overlay_some(&mut self.catalog_mode, section.mode.take());
            super::overlay_some(&mut self.save_catalog_name, section.default_save_target.take());
        }
    }

    /// Move the `unused` policies to [`Self::warn_unused_overrides`] and
    /// [`Self::catalog_prune`], and leave each package map flat.
    pub(super) fn flatten_package_maps(&mut self) {
        self.warn_unused_overrides =
            warn_unused(self.overrides.as_ref()).or(self.warn_unused_overrides);
        self.catalog_prune = self.prunes_a_catalog().or(self.catalog_prune);
        self.overrides = self.overrides
            .take()
            .map(Rules::into_rules)
            .map(Rules::Flat);
        if let Some(DefaultCatalog::Section(section)) = &mut self.catalog {
            super::overlay_some(&mut self.catalog_mode, section.mode);
            super::overlay_some(&mut self.save_catalog_name, section.default_save_target.take());
        }
        self.catalog = self.catalog
            .take()
            .map(DefaultCatalog::into_entries)
            .map(DefaultCatalog::Flat);
        if let Some(catalogs) = &mut self.catalogs {
            for catalog in catalogs.values_mut() {
                let entries = std::mem::replace(catalog, NamedCatalog::Flat(IndexMap::new()));
                *catalog = NamedCatalog::Flat(entries.into_entries());
            }
        }
        self.flatten_patched_dependencies();
    }

    fn flatten_patched_dependencies(&mut self) {
        let fallback_policy = self.allow_unused_patches.map(|allow| {
            if allow { UnusedPatchPolicy::Warn } else { UnusedPatchPolicy::Error }
        });
        let Some(setting) = self.patched_dependencies.take() else {
            self.unused_patch_policy = fallback_policy;
            return;
        };
        let (section_unused, entries) = match setting {
            PatchedDependenciesSetting::Section(section) => (section.unused, section.rules),
            PatchedDependenciesSetting::Flat(entries) => (None, entries),
        };
        if let Some(policy) = section_unused.or(self.unused_patch_policy).or(fallback_policy) {
            self.unused_patch_policy = Some(policy);
            self.allow_unused_patches = Some(policy != UnusedPatchPolicy::Error);
        }
        let flat = self.collect_patch_metadata(entries);
        self.patched_dependencies = Some(PatchedDependenciesSetting::Flat(flat));
    }

    fn collect_patch_metadata(
        &mut self,
        entries: IndexMap<String, PatchedDependencySpec>,
    ) -> IndexMap<String, PatchedDependencySpec> {
        let mut flat = IndexMap::with_capacity(entries.len());
        for (key, spec) in entries {
            let path = match spec {
                PatchedDependencySpec::Path(path) => path,
                PatchedDependencySpec::Detailed(detail) => {
                    if let Some(entry_unused) = detail.unused {
                        self.unused_patch_policies
                            .get_or_insert_with(Default::default)
                            .insert(key.clone(), entry_unused);
                    }
                    if let Some(fixes) = detail.fixes {
                        self.patch_fixes
                            .get_or_insert_with(Default::default)
                            .insert(key.clone(), fixes);
                    }
                    detail.path
                }
            };
            flat.insert(key, PatchedDependencySpec::Path(path));
        }
        flat
    }

    /// Record `catalogMode` and `saveCatalogName` under both spellings.
    pub(crate) fn mirror_catalog_options(&self, target: &mut Map<String, Value>) {
        let section = self.catalog.as_ref().and_then(MapSetting::section);
        let mode = section.and_then(|section| section.mode).or(self.catalog_mode);
        let default_save_target = section
            .and_then(|section| section.default_save_target.as_ref())
            .or(self.save_catalog_name.as_ref());
        for (field, alias, value) in [
            ("mode", "catalogMode", mode.map(|mode| serde_json::json!(mode))),
            ("defaultSaveTarget", "saveCatalogName", default_save_target.cloned().map(Value::from)),
        ] {
            if let Some(value) = value {
                if let Some(nested) = target
                    .get_mut("catalog")
                    .and_then(|catalog| explicit_option(catalog, "entries", field))
                {
                    nested.clone_from(&value);
                }
                target.insert(alias.to_owned(), value);
            }
        }
    }
}

fn explicit_option<'a>(section: &'a mut Value, marker: &str, field: &str) -> Option<&'a mut Value> {
    section.get(marker)?.as_object()?;
    section.get_mut(field).filter(|value| value.is_string())
}
