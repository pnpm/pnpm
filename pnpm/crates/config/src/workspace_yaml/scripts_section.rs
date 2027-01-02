#![expect(
    clippy::option_option,
    reason = "outer None inherits the setting, inner None clears an inherited value"
)]

use super::{
    init_section::insert_section_nulls,
    overlay_some,
    settings::{
        WorkspaceSettings,
        deserialize_double_option,
    },
};
use crate::VerifyDepsBeforeRun;
use pnpm_workspace::SCRIPTS_FIELD_ALIASES;
use serde::{
    Deserialize,
    Serialize,
};

/// The `scripts` section. Each field wins over its flat counterpart in
/// [`SCRIPTS_FIELD_ALIASES`].
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScriptsSettings {
    pub concurrency: Option<i32>,
    pub required: Option<Vec<String>>,
    pub pre_post: Option<bool>,
    #[serde(
        default,
        deserialize_with = "deserialize_double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub shell: Option<Option<String>>,
    pub shell_emulator: Option<bool>,
    #[serde(
        default,
        deserialize_with = "deserialize_double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub node_options: Option<Option<String>>,
    pub verify_deps: Option<VerifyDepsBeforeRun>,
}

impl WorkspaceSettings {
    pub(super) fn expand_scripts_delta(
        map: &mut serde_json::Map<String, serde_json::Value>,
    ) -> serde_json::Result<()> {
        let Some(section) = map.remove("scripts") else { return Ok(()) };
        insert_section_nulls(map, &section, &SCRIPTS_FIELD_ALIASES);
        let mut settings = Self { scripts: serde_json::from_value(section)?, ..Self::default() };
        settings.flatten_scripts();
        crate::insert_set_fields(map, &settings);
        Ok(())
    }

    pub(super) fn flatten_scripts(&mut self) {
        let Some(section) = self.scripts.take() else { return };
        overlay_some(&mut self.workspace_concurrency, section.concurrency);
        overlay_some(&mut self.required_scripts, section.required);
        overlay_some(&mut self.enable_pre_post_scripts, section.pre_post);
        overlay_some(&mut self.script_shell, section.shell);
        overlay_some(&mut self.shell_emulator, section.shell_emulator);
        overlay_some(&mut self.node_options, section.node_options);
        overlay_some(&mut self.verify_deps_before_run, section.verify_deps);
    }
}
