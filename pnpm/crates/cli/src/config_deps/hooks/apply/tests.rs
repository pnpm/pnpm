use super::filter_hook_delta;
use pnpm_config::{
    Config,
    InitType,
};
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

#[test]
fn grouped_init_hook_respects_individual_cli_options() {
    let mut config = Config {
        init_type: InitType::Module,
        init_license: None,
        init_author_name: None,
        cli_settings: ["initType", "initLicense", "initAuthorName"].map(str::to_owned).into(),
        ..Config::default()
    };
    let hook = json!({"init":{"type":"commonjs","license":"MIT","author":{"name":"pnpm","email":"dev@pnpm.com"}}});
    super::apply_hook_delta(&mut config, &json!({}), &hook, std::path::Path::new(".")).unwrap();
    assert_eq!(config.init_type, InitType::Module);
    assert_eq!(config.init_license, None);
    assert_eq!(config.init_author_name, None);
    assert_eq!(config.init_author_email.as_deref(), Some("dev@pnpm.com"));
}

#[test]
fn clearing_init_author_resets_all_author_settings() {
    let mut config = Config {
        init_author_name: Some("pnpm".to_owned()),
        init_author_email: Some("dev@pnpm.com".to_owned()),
        init_author_url: Some("https://pnpm.io".to_owned()),
        ..Config::default()
    };
    let hook = json!({"init":{"author":null}});
    super::apply_hook_delta(&mut config, &json!({}), &hook, std::path::Path::new(".")).unwrap();
    assert_eq!(config.init_author_name, None);
    assert_eq!(config.init_author_email, None);
    assert_eq!(config.init_author_url, None);
}

#[test]
fn clearing_init_preserves_flat_values_set_by_the_same_hook() {
    let mut config = Config {
        init_license: Some("MIT".to_owned()),
        init_version: Some("2.0.0".to_owned()),
        ..Config::default()
    };
    let input = json!({"init":{"license":"MIT","version":"2.0.0"}});
    let hook = json!({"init":null,"initVersion":"3.0.0"});
    super::apply_hook_delta(&mut config, &input, &hook, std::path::Path::new(".")).unwrap();
    assert_eq!(config.init_license, None);
    assert_eq!(config.init_version.as_deref(), Some("3.0.0"));
}

#[test]
fn an_invalid_fetch_duration_names_fetch_in_the_error() {
    let mut config = Config::default();
    let hook = json!({"fetch": {"timeout": "soon"}});
    let error = super::apply_hook_delta(&mut config, &json!({}), &hook, std::path::Path::new("."))
        .unwrap_err();
    assert!(format!("{error}").contains("fetch"), "{error}");
}

#[test]
fn a_hook_can_move_the_script_shell_into_the_scripts_section() {
    let mut config = Config {
        script_shell: Some("zsh".to_owned()),
        cli_settings: ["workspaceConcurrency".to_owned()].into(),
        workspace_concurrency: 2,
        ..Config::default()
    };
    let input = json!({"scriptShell": "zsh"});
    let hook = json!({"scripts": {"shell": "bash", "concurrency": 9, "prePost": false}});
    super::apply_hook_delta(&mut config, &input, &hook, std::path::Path::new(".")).unwrap();
    assert_eq!(config.script_shell.as_deref(), Some("bash"));
    assert_eq!(config.workspace_concurrency, 2);
    assert!(!config.enable_pre_post_scripts);
}
