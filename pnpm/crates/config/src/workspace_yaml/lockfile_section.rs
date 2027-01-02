use super::{
    LockfileSetting,
    overlay_some,
    sections::{
        LockfileSettings,
        PerBranchSettings,
    },
    settings::WorkspaceSettings,
};
use crate::Config;
use pnpm_workspace::LOCKFILE_FIELD_ALIASES;
use serde_json::{
    Map,
    Value,
};

impl WorkspaceSettings {
    /// Expand the lockfile fields a hook changed into their flat settings, so
    /// that each one can be checked against the command line on its own. The
    /// fields that only exist inside the section stay under `lockfile`.
    pub(super) fn expand_lockfile_delta(map: &mut Map<String, Value>) -> serde_json::Result<()> {
        let Some(section) = map.remove("lockfile") else { return Ok(()) };
        if !section.is_object() {
            if section.is_null() {
                super::init_section::insert_section_nulls(map, &section, &LOCKFILE_FIELD_ALIASES);
            }
            map.insert("lockfile".to_owned(), section);
            return Ok(());
        }
        super::init_section::insert_section_nulls(map, &section, &LOCKFILE_FIELD_ALIASES);
        let has_include_resolution = section.get("includeResolutionSettings").is_some();
        let has_integrity_target = section.get("integrityTarget").is_some();
        let has_format = section.get("format").is_some();
        let parsed: LockfileSettings = serde_json::from_value(section)?;
        let mut remaining = Map::new();
        if has_include_resolution {
            remaining.insert(
                "includeResolutionSettings".to_owned(),
                serde_json::to_value(parsed.include_resolution_settings)?,
            );
        }
        if has_integrity_target {
            remaining.insert(
                "integrityTarget".to_owned(),
                serde_json::to_value(parsed.integrity_target)?,
            );
        }
        if has_format {
            remaining.insert("format".to_owned(), serde_json::to_value(parsed.format)?);
        }
        let mut settings =
            Self { lockfile: Some(LockfileSetting::Settings(parsed)), ..Self::default() };
        settings.flatten_lockfile();
        settings.lockfile = None;
        crate::insert_set_fields(map, &settings);
        // An empty section would reset the fields that stay in it, which the
        // hook never saw and so could not have kept.
        let section =
            if remaining.is_empty() { Value::Bool(true) } else { Value::Object(remaining) };
        map.insert("lockfile".to_owned(), section);
        Ok(())
    }

    pub(crate) fn flatten_lockfile(&mut self) {
        let Some(LockfileSetting::Settings(section)) = self.lockfile.as_mut() else { return };
        let per_branch = section.per_branch
            .take()
            .map(PerBranchSettings::from)
            .unwrap_or_default();
        overlay_some(&mut self.lockfile_dir, section.dir.take());
        overlay_some(&mut self.lockfile_include_tarball_url, section.include_tarball_url.take());
        overlay_some(&mut self.exclude_links_from_lockfile, section.exclude_links.take());
        overlay_some(&mut self.shared_workspace_lockfile, section.shared.take());
        overlay_some(&mut self.git_branch_lockfile, per_branch.enabled);
        overlay_some(&mut self.merge_git_branch_lockfiles, per_branch.merge);
        overlay_some(&mut self.merge_git_branch_lockfiles_branch_pattern, per_branch.merge_on);
    }

    /// The section form turns the lockfile on, and a field it leaves out
    /// takes its default, as in `sideEffectsCache`.
    pub(super) fn apply_lockfile(&mut self, config: &mut Config) {
        match self.lockfile.take() {
            Some(LockfileSetting::Enabled(enabled)) => config.lockfile = enabled,
            Some(LockfileSetting::Settings(settings)) => {
                config.lockfile = true;
                config.lockfile_include_resolution_settings = settings
                    .include_resolution_settings
                    .unwrap_or(false);
                config.lockfile_integrity_target = settings.integrity_target.unwrap_or_default();
                config.lockfile_format = settings.format.unwrap_or_default();
            }
            None => {}
        }
    }
}
