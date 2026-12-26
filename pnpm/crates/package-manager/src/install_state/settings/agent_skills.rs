use super::SettingsComparison;
use pnpm_config::Config;
use pnpm_workspace_state::WorkspaceStateSettings;

/// The agent skills settings, recorded only when set. pnpm v11 has no such
/// settings.
pub(super) fn agent_skills_settings(config: &Config) -> WorkspaceStateSettings {
    WorkspaceStateSettings {
        allow_skills: (!config.allow_skills.is_empty()).then(|| {
            config.allow_skills
                .iter()
                .filter_map(|(spec, decision)| {
                    serde_json::to_value(decision)
                        .ok()
                        .map(|decided| (spec.clone(), decided))
                })
                .collect()
        }),
        skills_dirs: config.skills_dirs.clone(),
        skills_gitignore: (!config.lists_skill_links_in_gitignore()).then_some(false),
        ..Default::default()
    }
}

impl SettingsComparison<'_> {
    pub(super) fn agent_skills_drift(&self) -> Option<&'static str> {
        let (recorded, live) = (self.recorded, self.live);
        let allow_skills_drift =
            recorded.allow_skills != live.allow_skills && !self.pruned_allow_skills_match();
        [
            ("allowSkills", allow_skills_drift),
            ("skills.dirs", recorded.skills_dirs != live.skills_dirs),
            ("skills.gitignore", recorded.skills_gitignore != live.skills_gitignore),
        ]
        .into_iter()
        .find(|(key, differs)| *differs && !self.ignored.contains(key))
        .map(|(key, _)| key)
    }
}
