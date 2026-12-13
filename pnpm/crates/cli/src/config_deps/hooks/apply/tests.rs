use super::filter_hook_delta;
use pnpm_config::Config;
use pretty_assertions::assert_eq;
use serde_json::json;

#[test]
fn a_cli_skills_dirs_keeps_the_skills_section_out_of_the_delta() {
    let config = Config { cli_settings: ["skillsDirs".to_string()].into(), ..Config::default() };

    let delta = filter_hook_delta(&config, json!({ "skills": { "dirs": [] }, "saveExact": true }));

    assert_eq!(delta, json!({ "saveExact": true }));
}
