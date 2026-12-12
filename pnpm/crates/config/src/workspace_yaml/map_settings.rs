use super::{
    PatchedDependenciesSetting,
    PatchedDependencySpec,
    WorkspaceSettings,
};
use pnpm_patching_config::UnusedPatchPolicy;
use pnpm_workspace::map_settings::{
    CatalogCleanup,
    DefaultCatalog,
    MapSetting,
    Rules,
    WarningPolicy,
};
use serde_json::{
    Map,
    Value,
};

fn warn_unused<MapType>(rules: Option<&Rules<MapType>>, alias: Option<bool>) -> Option<bool> {
    rules
        .and_then(MapSetting::section)
        .and_then(|section| section.unused)
        .map(|mode| mode == WarningPolicy::Warn)
        .or(alias)
}

impl WorkspaceSettings {
    fn prune_catalog(&self) -> Option<bool> {
        self.catalog
            .as_ref()
            .and_then(MapSetting::section)
            .and_then(|section| section.unused)
            .map(|mode| mode == CatalogCleanup::Prune)
            .or(self.catalog_prune)
            .or(self.cleanup_unused_catalogs)
    }

    /// A config dependency's settings are compared key by key against the resolved
    /// settings and the environment, using the same keys for both spellings.
    pub(super) fn flatten_package_maps(&mut self) {
        self.warn_unused_overrides =
            warn_unused(self.overrides.as_ref(), self.warn_unused_overrides);
        self.catalog_prune = self.prune_catalog();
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
        entries: indexmap::IndexMap<String, PatchedDependencySpec>,
    ) -> indexmap::IndexMap<String, PatchedDependencySpec> {
        let mut flat = indexmap::IndexMap::with_capacity(entries.len());
        for (key, spec) in entries {
            let path = match spec {
                PatchedDependencySpec::Path(path) => path,
                PatchedDependencySpec::Detailed(detail) => {
                    if let Some(entry_unused) = detail.unused {
                        self.unused_patch_policies
                            .get_or_insert_with(Default::default)
                            .insert(key.clone(), entry_unused);
                    }
                    if !detail.fixes.is_empty() {
                        self.patch_fixes
                            .get_or_insert_with(Default::default)
                            .insert(key.clone(), detail.fixes);
                    }
                    detail.path
                }
            };
            flat.insert(key, PatchedDependencySpec::Path(path));
        }
        flat
    }

    fn mirror_catalog_options(&self, target: &mut Map<String, Value>) {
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

    pub(crate) fn mirror_map_policies(&self, target: &mut Map<String, Value>) {
        self.mirror_catalog_options(target);
        for (name, marker, key, mode, enabled) in [
            (
                "overrides",
                "rules",
                "warnUnusedOverrides",
                "warn",
                warn_unused(self.overrides.as_ref(), self.warn_unused_overrides),
            ),
            ("catalog", "entries", "catalogPrune", "prune", self.prune_catalog()),
        ] {
            let Some(enabled) = enabled else { continue };
            target.insert(key.to_owned(), Value::Bool(enabled));
            if let Some(unused) =
                target.get_mut(name).and_then(|section| explicit_option(section, marker, "unused"))
            {
                *unused = Value::from(if enabled { mode } else { "ignore" });
            }
        }
    }
}

fn explicit_option<'a>(section: &'a mut Value, marker: &str, field: &str) -> Option<&'a mut Value> {
    section.get(marker)?.as_object()?;
    section.get_mut(field).filter(|value| value.is_string())
}
