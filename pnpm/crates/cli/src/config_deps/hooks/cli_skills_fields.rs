use pnpm_config::Config;
use serde_json::{
    Map,
    Value,
};

/// Drop the fields of the `skills` section that the command line set.
/// `--config.skills.<field>` is recorded as `skills<Field>`.
pub(super) fn drop_cli_skills_fields(config: &Config, delta: &mut Map<String, Value>) {
    let Some(skills) = delta.get_mut("skills").and_then(Value::as_object_mut) else {
        return;
    };
    for (field, cli_setting) in [("dirs", "skillsDirs"), ("gitignore", "skillsGitignore")] {
        if config.cli_settings.contains(cli_setting) {
            skills.remove(field);
        }
    }
    if skills.is_empty() {
        delta.remove("skills");
    }
}
