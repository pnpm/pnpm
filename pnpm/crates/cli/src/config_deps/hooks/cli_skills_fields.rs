use pnpm_config::Config;
use serde_json::{
    Map,
    Value,
};

const CLI_SETTING_OF_FIELD: [(&str, &str); 2] =
    [("dirs", "skillsDirs"), ("gitignore", "skillsGitignore")];

/// Drop the fields of the `skills` section that the command line set.
/// `--config.skills.<field>` is recorded as `skills<Field>`. A delta that
/// resets the whole section is dropped when the command line set any field
/// of it.
pub(super) fn drop_cli_skills_fields(config: &Config, delta: &mut Map<String, Value>) {
    let set_on_cli = |(_, cli_setting): &(&str, &str)| config.cli_settings.contains(*cli_setting);
    let Some(skills) = delta.get_mut("skills") else { return };
    let emptied = match skills.as_object_mut() {
        Some(skills) => {
            for (field, _) in CLI_SETTING_OF_FIELD.iter().filter(|entry| set_on_cli(entry)) {
                skills.remove(*field);
            }
            skills.is_empty()
        }
        None => CLI_SETTING_OF_FIELD.iter().any(set_on_cli),
    };
    if emptied {
        delta.remove("skills");
    }
}
