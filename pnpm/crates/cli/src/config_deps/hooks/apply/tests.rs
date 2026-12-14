use super::filter_hook_delta;
use pnpm_config::Config;
use pretty_assertions::assert_eq;
use serde_json::json;

#[test]
fn a_cli_skills_field_stays_out_of_the_delta() {
    let hook_delta = json!({ "skills": { "dirs": [], "gitignore": false }, "saveExact": true });
    for (cli_settings, kept) in [
        (&["skillsDirs"][..], json!({ "skills": { "gitignore": false }, "saveExact": true })),
        (&["skillsGitignore"][..], json!({ "skills": { "dirs": [] }, "saveExact": true })),
        (&["skillsDirs", "skillsGitignore"][..], json!({ "saveExact": true })),
    ] {
        let config = Config {
            cli_settings: cli_settings
                .iter()
                .map(ToString::to_string)
                .collect(),
            ..Config::default()
        };

        assert_eq!(filter_hook_delta(&config, hook_delta.clone()), kept, "{cli_settings:?}");
    }
}

#[test]
fn a_skills_reset_does_not_clear_a_cli_skills_field() {
    let hook_delta = json!({ "skills": null, "saveExact": true });
    let config =
        Config { cli_settings: ["skillsGitignore".to_string()].into(), ..Config::default() };

    assert_eq!(filter_hook_delta(&config, hook_delta.clone()), json!({ "saveExact": true }));
    assert_eq!(filter_hook_delta(&Config::default(), hook_delta.clone()), hook_delta);
}
