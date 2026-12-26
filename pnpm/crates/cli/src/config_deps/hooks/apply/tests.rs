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

#[test]
fn grouped_hook_age_policy_respects_individual_cli_options() {
    let mut config = Config {
        minimum_release_age: Some(0),
        minimum_release_age_strict: Some(false),
        minimum_release_age_ignore_missing_time: true,
        cli_settings: [
            "minimumReleaseAge",
            "minimumReleaseAgeStrict",
            "minimumReleaseAgeExclude",
            "minimumReleaseAgeExcludePrune",
        ]
        .map(str::to_owned)
        .into(),
        ..Config::default()
    };
    let hook =
        json!({"agePolicy":{"min":"7d","onFail":"error","exclude":["example"],"unused":"prune"}});
    super::apply_hook_delta(&mut config, &json!({}), &hook, std::path::Path::new(".")).unwrap();
    assert_eq!(config.minimum_release_age, Some(0));
    assert_eq!(config.minimum_release_age_strict, Some(false));
    assert_eq!(config.minimum_release_age_exclude, None);
    assert!(!config.minimum_release_age_exclude_prune);
    assert!(!config.minimum_release_age_ignore_missing_time);
}

#[test]
fn clearing_the_group_preserves_flat_values_set_by_the_same_hook() {
    let mut config = Config { minimum_release_age: Some(60), ..Config::default() };
    let input = json!({"agePolicy":{"min":60}});
    let hook = json!({"agePolicy":null,"minimumReleaseAge":120,"minimumReleaseAgeStrict":false});
    super::apply_hook_delta(&mut config, &input, &hook, std::path::Path::new(".")).unwrap();
    assert_eq!(config.minimum_release_age, Some(120));
    assert_eq!(config.minimum_release_age_strict, Some(false));
}
