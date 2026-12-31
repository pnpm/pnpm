use super::{
    LockfileSetting,
    overlay_some,
    sections::{
        GitBranchSettings,
        LockfileSettings,
    },
    settings::WorkspaceSettings,
};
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
        map.insert("lockfile".to_owned(), Value::Object(remaining));
        Ok(())
    }

    pub(crate) fn flatten_lockfile(&mut self) {
        let Some(LockfileSetting::Settings(section)) = self.lockfile.as_mut() else { return };
        let git_branch = section.git_branch
            .take()
            .map(GitBranchSettings::from)
            .unwrap_or_default();
        overlay_some(&mut self.lockfile_dir, section.dir.take());
        overlay_some(&mut self.lockfile_include_tarball_url, section.include_tarball_url.take());
        overlay_some(&mut self.exclude_links_from_lockfile, section.exclude_links.take());
        overlay_some(&mut self.shared_workspace_lockfile, section.shared.take());
        overlay_some(&mut self.git_branch_lockfile, git_branch.enabled);
        overlay_some(&mut self.merge_git_branch_lockfiles, git_branch.merge);
        overlay_some(
            &mut self.merge_git_branch_lockfiles_branch_pattern,
            git_branch.merge_branch_pattern,
        );
    }
}
