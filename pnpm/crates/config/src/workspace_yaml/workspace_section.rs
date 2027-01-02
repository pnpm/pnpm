use super::{
    init_section::insert_section_nulls,
    overlay_some,
    settings::WorkspaceSettings,
};
use crate::{
    Config,
    LinkWorkspacePackages,
};
use pnpm_workspace::WORKSPACE_FIELD_ALIASES;
use serde::{
    Deserialize,
    Serialize,
    de::{
        IntoDeserializer,
        MapAccess,
        Visitor,
        value::MapAccessDeserializer,
    },
};
use serde_json::{
    Map,
    Value,
};
use std::fmt;

/// The `workspace` section. Each field wins over its flat counterparts in
/// [`WORKSPACE_FIELD_ALIASES`].
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceSectionSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_resolution: Option<LocalResolutionSetting>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cycles: Option<WorkspaceCyclesPolicy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub add_to_root: Option<AddToRootPolicy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symlink_local_deps: Option<SymlinkLocalDeps>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync_local_deps_after_scripts: Option<Vec<String>>,
}

/// When a dependency declared with a plain version or range resolves to a
/// workspace package. A `workspace:` range always does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LocalResolution {
    Explicit,
    Prefer,
    IfNewest,
}

/// What a workspace dependency cycle does to an install or a recursive run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkspaceCyclesPolicy {
    Warn,
    Ignore,
    Error,
}

/// What `pnpm add` does in the workspace root without `--workspace-root`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AddToRootPolicy {
    Error,
    Warn,
    Allow,
}

/// Whether a workspace dependency is a symlink to the project or a copy of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SymlinkLocalDeps {
    Always,
    WhenPossible,
    Never,
}

/// The `workspace.localResolution` field: the mode alone, or an object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum LocalResolutionSetting {
    Mode(LocalResolution),
    Options(LocalResolutionOptions),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalResolutionOptions {
    pub mode: LocalResolution,
    /// Apply `mode` to the dependencies of dependencies too.
    #[serde(default)]
    pub transitive: bool,
}

impl<'de> Deserialize<'de> for LocalResolutionSetting {
    fn deserialize<Deserializer>(deserializer: Deserializer) -> Result<Self, Deserializer::Error>
    where
        Deserializer: serde::Deserializer<'de>,
    {
        deserializer.deserialize_any(LocalResolutionVisitor)
    }
}

struct LocalResolutionVisitor;

impl<'de> Visitor<'de> for LocalResolutionVisitor {
    type Value = LocalResolutionSetting;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("explicit, prefer, if-newest, or an object with a mode")
    }

    fn visit_str<Error>(self, value: &str) -> Result<Self::Value, Error>
    where
        Error: serde::de::Error,
    {
        LocalResolution::deserialize(value.into_deserializer()).map(LocalResolutionSetting::Mode)
    }

    fn visit_map<Access>(self, map: Access) -> Result<Self::Value, Access::Error>
    where
        Access: MapAccess<'de>,
    {
        let options = LocalResolutionOptions::deserialize(MapAccessDeserializer::new(map))?;
        if options.transitive && options.mode == LocalResolution::Explicit {
            return Err(serde::de::Error::custom(
                "transitive: true needs mode: prefer or mode: if-newest",
            ));
        }
        Ok(LocalResolutionSetting::Options(options))
    }
}

impl From<LocalResolutionSetting> for LocalResolutionOptions {
    fn from(setting: LocalResolutionSetting) -> Self {
        match setting {
            LocalResolutionSetting::Mode(mode) => Self { mode, transitive: false },
            LocalResolutionSetting::Options(options) => options,
        }
    }
}

impl LocalResolutionOptions {
    fn link_workspace_packages(self) -> LinkWorkspacePackages {
        match (self.mode, self.transitive) {
            (LocalResolution::Explicit, _) => LinkWorkspacePackages::Off,
            (_, false) => LinkWorkspacePackages::DirectOnly,
            (_, true) => LinkWorkspacePackages::Deep,
        }
    }
}

impl WorkspaceSettings {
    pub(super) fn expand_workspace_section_delta(
        map: &mut Map<String, Value>,
    ) -> serde_json::Result<()> {
        let Some(section) = map.remove("workspace") else { return Ok(()) };
        insert_section_nulls(map, &section, &WORKSPACE_FIELD_ALIASES);
        let mut settings = Self { workspace: serde_json::from_value(section)?, ..Self::default() };
        settings.flatten_workspace_section();
        crate::insert_set_fields(map, &settings);
        Ok(())
    }

    /// Move the section's fields to their flat settings. The fields that say
    /// more than their flat settings stay in the section, for
    /// [`Self::apply_workspace_section`].
    pub(super) fn flatten_workspace_section(&mut self) {
        let Some(section) = self.workspace.take() else { return };
        if let Some(local_resolution) = section.local_resolution.map(LocalResolutionOptions::from) {
            self.link_workspace_packages = Some(local_resolution.link_workspace_packages());
            self.prefer_workspace_packages = Some(local_resolution.mode == LocalResolution::Prefer);
        }
        if let Some(cycles) = section.cycles {
            self.ignore_workspace_cycles = Some(cycles == WorkspaceCyclesPolicy::Ignore);
            self.disallow_workspace_cycles = Some(cycles == WorkspaceCyclesPolicy::Error);
        }
        if let Some(add_to_root) = section.add_to_root {
            self.ignore_workspace_root_check = Some(add_to_root == AddToRootPolicy::Allow);
        }
        if let Some(symlink_local_deps) = section.symlink_local_deps {
            self.inject_workspace_packages = Some(symlink_local_deps != SymlinkLocalDeps::Always);
            self.dedupe_injected_deps = Some(symlink_local_deps != SymlinkLocalDeps::Never);
        }
        overlay_some(
            &mut self.sync_injected_deps_after_scripts,
            section.sync_local_deps_after_scripts,
        );
        let remaining = WorkspaceSectionSettings {
            add_to_root: section.add_to_root,
            symlink_local_deps: section.symlink_local_deps,
            ..WorkspaceSectionSettings::default()
        };
        self.workspace = (remaining != WorkspaceSectionSettings::default()).then_some(remaining);
    }

    pub(super) fn apply_workspace_section(&mut self, config: &mut Config) {
        let Some(section) = self.workspace.take() else { return };
        if let Some(add_to_root) = section.add_to_root {
            config.warn_on_add_to_workspace_root = add_to_root == AddToRootPolicy::Warn;
        }
        if section.symlink_local_deps.is_some() {
            config.ignore_injected_markers = true;
        }
    }
}

impl WorkspaceSectionSettings {
    /// The section as `config` resolved it, whichever spelling set a field.
    #[must_use]
    pub fn from_resolved(config: &Config) -> Self {
        Self {
            local_resolution: Some(resolved_local_resolution(config)),
            cycles: Some(if config.ignore_workspace_cycles {
                WorkspaceCyclesPolicy::Ignore
            } else if config.disallow_workspace_cycles {
                WorkspaceCyclesPolicy::Error
            } else {
                WorkspaceCyclesPolicy::Warn
            }),
            add_to_root: Some(if config.ignore_workspace_root_check {
                AddToRootPolicy::Allow
            } else if config.warn_on_add_to_workspace_root {
                AddToRootPolicy::Warn
            } else {
                AddToRootPolicy::Error
            }),
            symlink_local_deps: Some(if !config.inject_workspace_packages {
                SymlinkLocalDeps::Always
            } else if config.dedupe_injected_deps {
                SymlinkLocalDeps::WhenPossible
            } else {
                SymlinkLocalDeps::Never
            }),
            sync_local_deps_after_scripts: Some(config.sync_injected_deps_after_scripts.clone()),
        }
    }
}

fn resolved_local_resolution(config: &Config) -> LocalResolutionSetting {
    let mode = if config.prefer_workspace_packages {
        LocalResolution::Prefer
    } else {
        LocalResolution::IfNewest
    };
    match config.link_workspace_packages {
        LinkWorkspacePackages::Off => LocalResolutionSetting::Mode(LocalResolution::Explicit),
        LinkWorkspacePackages::DirectOnly => LocalResolutionSetting::Mode(mode),
        LinkWorkspacePackages::Deep => {
            LocalResolutionSetting::Options(LocalResolutionOptions { mode, transitive: true })
        }
    }
}
