use super::filter_hook_delta;
use pnpm_config::Config;
use pretty_assertions::assert_eq;
use serde_json::json;

#[test]
fn a_cli_skills_field_keeps_the_skills_section_out_of_the_delta() {
    for field in ["skillsDirs", "skillsGitignore"] {
        let config = Config { cli_settings: [field.to_string()].into(), ..Config::default() };

        let delta =
            filter_hook_delta(&config, json!({ "skills": { "dirs": [] }, "saveExact": true }));

        assert_eq!(delta, json!({ "saveExact": true }), "{field}");
    }
}
