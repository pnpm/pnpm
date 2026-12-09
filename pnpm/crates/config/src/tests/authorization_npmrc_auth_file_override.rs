use super::{
    Config,
    EnvVar,
    EnvVarOs,
    GetCurrentDir,
    GetHomeDir,
    HostNoHome,
    LinkProbe,
    LoadWorkspaceYamlError,
    OsString,
    Path,
    PathBuf,
    STORED_LOGIN,
    SettingsRead,
    assert_eq,
    capture_warnings,
    fs,
    io,
    load_with_auth_file,
    load_with_project_and_user,
    tempdir,
    try_load_with_project_and_user,
    unscoped_auth_problems,
    write_file,
    write_registry_auth_file,
};

#[test]
pub fn npmrc_auth_file_override_supplies_auth() {
    let project = tempdir().expect("project tempdir");
    let auth = tempdir().expect("auth tempdir");
    let auth_file = auth.path().join("custom-npmrc");
    fs::write(
        &auth_file,
        "registry=https://registry.example.com/\n\
         //registry.example.com/:_authToken=secret-token\n",
    )
    .expect("write auth file");

    let config = Config { npmrc_auth_file: Some(auth_file), ..Config::default() }
        .current::<HostNoHome>(project.path())
        .expect("load config");

    assert_eq!(config.registry, "https://registry.example.com/");
    assert_eq!(
        config.auth_headers.for_url("https://registry.example.com/some-pkg").as_deref(),
        Some("Bearer secret-token"),
    );
}

/// The `.npmrc` an `npmrcAuthFile` points at is trusted, so its `_auth`
/// authenticates the package-manager bootstrap too, the path a
/// `devEngines` pin resolves `@pnpm/exe` through (pnpm/pnpm#14257).
#[test]
pub fn npmrc_auth_file_override_supplies_basic_auth_to_bootstrap() {
    let project = tempdir().expect("project tempdir");
    let auth = tempdir().expect("auth tempdir");
    let auth_file = auth.path().join("custom-npmrc");
    let pair = pnpm_network::base64_encode("alice:p@ss");
    fs::write(
        &auth_file,
        format!(
            "registry=https://registry.example.com/\n\
             //registry.example.com/:_auth={pair}\n",
        ),
    )
    .expect("write auth file");

    let config = Config { npmrc_auth_file: Some(auth_file), ..Config::default() }
        .current::<HostNoHome>(project.path())
        .expect("load config");

    assert_eq!(
        config.package_manager_bootstrap.auth_headers
            .for_url_with_package("https://registry.example.com/@pnpm%2Fexe", Some("@pnpm/exe"))
            .as_deref(),
        Some(format!("Basic {pair}").as_str()),
    );
}

#[test]
pub fn npmrc_auth_file_from_pnpm_config_env() {
    fake_env!(load_with_fake_env);
    let project = tempdir().expect("project tempdir");
    let auth = tempdir().expect("auth tempdir");
    let auth_file = auth.path().join("ci-npmrc");
    write_registry_auth_file(&auth_file, "https://ci.example.com/", "ci-token");

    set_fake_env(&[("PNPM_CONFIG_NPMRC_AUTH_FILE", auth_file.to_str().unwrap())]);
    let config = load_with_fake_env(project.path());

    assert_eq!(config.registry, "https://ci.example.com/");
    assert_eq!(
        config.auth_headers.for_url("https://ci.example.com/pkg").as_deref(),
        Some("Bearer ci-token"),
    );
}

#[test]
pub fn npmrc_auth_file_from_lowercase_pnpm_config_env() {
    fake_env!(load_with_fake_env);
    let project = tempdir().expect("project tempdir");
    let auth = tempdir().expect("auth tempdir");
    let auth_file = auth.path().join("ci-npmrc");
    write_registry_auth_file(&auth_file, "https://ci.example.com/", "ci-token");

    set_fake_env(&[("pnpm_config_npmrc_auth_file", auth_file.to_str().unwrap())]);
    let config = load_with_fake_env(project.path());

    assert_eq!(
        config.auth_headers.for_url("https://ci.example.com/pkg").as_deref(),
        Some("Bearer ci-token"),
    );
}

#[test]
pub fn npmrc_auth_file_empty_env_falls_through_to_userconfig() {
    fake_env!(load_with_fake_env);
    let project = tempdir().expect("project tempdir");
    let auth = tempdir().expect("auth tempdir");
    let auth_file = auth.path().join("user-npmrc");
    write_registry_auth_file(&auth_file, "https://user.example.com/", "user-token");

    set_fake_env(&[
        ("PNPM_CONFIG_NPMRC_AUTH_FILE", ""),
        ("PNPM_CONFIG_USERCONFIG", auth_file.to_str().unwrap()),
    ]);
    let config = load_with_fake_env(project.path());

    assert_eq!(
        config.auth_headers.for_url("https://user.example.com/pkg").as_deref(),
        Some("Bearer user-token"),
    );
}

#[test]
pub fn npmrc_auth_file_outranks_userconfig() {
    fake_env!(load_with_fake_env);
    let project = tempdir().expect("project tempdir");
    let auth = tempdir().expect("auth tempdir");
    let auth_file = auth.path().join("auth-file");
    let userconfig = auth.path().join("userconfig");
    write_registry_auth_file(&auth_file, "https://authfile.example.com/", "authfile-token");
    write_registry_auth_file(&userconfig, "https://userconfig.example.com/", "userconfig-token");

    set_fake_env(&[
        ("PNPM_CONFIG_NPMRC_AUTH_FILE", auth_file.to_str().unwrap()),
        ("PNPM_CONFIG_USERCONFIG", userconfig.to_str().unwrap()),
    ]);
    let config = load_with_fake_env(project.path());

    assert_eq!(config.registry, "https://authfile.example.com/");
    assert_eq!(
        config.auth_headers.for_url("https://authfile.example.com/pkg").as_deref(),
        Some("Bearer authfile-token"),
    );
}

#[test]
pub fn npmrc_auth_file_npm_config_userconfig_is_compat_fallback() {
    fake_env!(load_with_fake_env);
    let project = tempdir().expect("project tempdir");
    let auth = tempdir().expect("auth tempdir");
    let npm_file = auth.path().join("npm-userconfig");
    write_registry_auth_file(&npm_file, "https://npm.example.com/", "npm-token");

    set_fake_env(&[("npm_config_userconfig", npm_file.to_str().unwrap())]);
    let config = load_with_fake_env(project.path());
    assert_eq!(
        config.auth_headers.for_url("https://npm.example.com/pkg").as_deref(),
        Some("Bearer npm-token"),
    );

    let pnpm_file = auth.path().join("pnpm-userconfig");
    write_registry_auth_file(&pnpm_file, "https://pnpm.example.com/", "pnpm-token");
    set_fake_env(&[
        ("PNPM_CONFIG_USERCONFIG", pnpm_file.to_str().unwrap()),
        ("npm_config_userconfig", npm_file.to_str().unwrap()),
    ]);
    let config = load_with_fake_env(project.path());
    assert_eq!(
        config.auth_headers.for_url("https://pnpm.example.com/pkg").as_deref(),
        Some("Bearer pnpm-token"),
    );
}

#[test]
pub fn global_config_npmrc_auth_file_expands_env() {
    fake_env!(load_with_fake_env);
    let xdg = tempdir().expect("xdg tempdir");
    let config_dir = xdg.path().join("pnpm");
    fs::create_dir_all(&config_dir).expect("create config dir");

    let auth = tempdir().expect("auth tempdir");
    let auth_file = auth.path().join("global-npmrc");
    write_registry_auth_file(&auth_file, "https://global-auth.example.com/", "global-token");
    fs::write(config_dir.join("config.yaml"), "npmrcAuthFile: ${AUTH_FILE}\n")
        .expect("write global config.yaml");

    let project = tempdir().expect("project tempdir");
    set_fake_env(&[
        ("AUTH_FILE", auth_file.to_str().unwrap()),
        ("XDG_CONFIG_HOME", xdg.path().to_str().unwrap()),
    ]);
    let config = load_with_fake_env(project.path());

    assert_eq!(
        config.auth_headers.for_url("https://global-auth.example.com/pkg").as_deref(),
        Some("Bearer global-token"),
    );
}

/// Each unscoped per-registry setting fails the load, and the error names the
/// file and the URL-scoped key to write, under the file's own registry, never
/// the one the project `.npmrc` declares. No value reaches the error.
#[test]
pub fn unscoped_user_settings_fail_naming_their_scoped_keys() {
    let auth = tempdir().expect("auth tempdir");
    let user_file = auth.path().join("user-npmrc");
    write_file(
        &user_file,
        "registry=https://trusted.example.com/\n\
         _authToken=user-secret\n\
         _auth=dXNlcjpwYXNz\n\
         username=user\n\
         _password=cGFzcw==\n\
         tokenHelper=/bin/echo\n\
         cert=cert-pem\n\
         key=key-pem\n",
    );

    let problems = unscoped_auth_problems(try_load_with_project_and_user(
        "registry=https://attacker.example.com/\n",
        user_file.clone(),
        SettingsRead::All,
    ));

    let file = user_file.display();
    let expected: Vec<String> =
        ["_authToken", "_auth", "username", "_password", "tokenHelper", "cert", "key"]
            .iter()
            .map(|key| format!("{key} in {file} must be renamed to //trusted.example.com/:{key}"))
            .collect();
    assert_eq!(problems, expected);
}

/// A load that skips what this pnpm cannot read, such as the one that
/// switches to a pinned pnpm, leaves the unscoped settings out instead of
/// failing, and sends them nowhere.
#[test]
pub fn a_readable_load_leaves_unscoped_settings_out() {
    let auth = tempdir().expect("auth tempdir");
    let user_file = auth.path().join("user-npmrc");
    write_file(&user_file, "registry=https://trusted.example.com/\n_authToken=user-secret\n");

    let config =
        try_load_with_project_and_user("", user_file, SettingsRead::Readable).expect("load config");

    assert_eq!(config.auth_headers.for_url("https://trusted.example.com/pkg"), None);
    assert_eq!(config.raw_auth_config.get("_authToken"), None);
}

#[test]
pub fn url_scoped_env_auth_is_used_and_outranks_project_npmrc() {
    fake_env!(load_with_fake_env);
    let project = tempdir().expect("project tempdir");
    write_file(&project.path().join(".npmrc"), "//env2e.example.com/:_authToken=project-token\n");
    set_fake_env(&[("npm_config_//env2e.example.com/:_authToken", "env-token")]);

    let config = load_with_fake_env(project.path());

    assert_eq!(
        config.auth_headers.for_url("https://env2e.example.com/pkg").as_deref(),
        Some("Bearer env-token"),
    );
}

#[test]
pub fn url_scoped_env_auth_prefix_is_case_insensitive_end_to_end() {
    fake_env!(load_with_fake_env);
    let project = tempdir().expect("project tempdir");
    set_fake_env(&[("NPM_CONFIG_//env2e.example.com/:_authToken", "upper-token")]);

    let config = load_with_fake_env(project.path());

    assert_eq!(
        config.auth_headers.for_url("https://env2e.example.com/pkg").as_deref(),
        Some("Bearer upper-token"),
    );
}

#[test]
pub fn cli_config_auth_outranks_url_scoped_env_and_project_npmrc() {
    fake_env!();
    let project = tempdir().expect("project tempdir");
    write_file(&project.path().join(".npmrc"), "//env2e.example.com/:_authToken=project-token\n");
    set_fake_env(&[("npm_config_//env2e.example.com/:_authToken", "env-token")]);

    let config = Config {
        cli: crate::CliLayer {
            npmrc_tokens: vec![(
                "//env2e.example.com/:_authToken".to_string(),
                "cli-token".to_string(),
            )],
            ..crate::CliLayer::default()
        },
        ..Config::default()
    }
    .current::<FakeEnv>(project.path())
    .expect("load config");

    assert_eq!(
        config.auth_headers.for_url("https://env2e.example.com/pkg").as_deref(),
        Some("Bearer cli-token"),
    );
    assert_eq!(
        config.package_manager_bootstrap.auth_headers
            .for_url("https://env2e.example.com/pkg")
            .as_deref(),
        Some("Bearer cli-token"),
    );
    assert_eq!(
        config.raw_auth_config
            .get("//env2e.example.com/:_authToken")
            .and_then(serde_json::Value::as_str),
        Some("cli-token"),
    );
}

#[test]
pub fn unscoped_cli_config_auth_token_fails_naming_the_cli_registry() {
    let project = tempdir().expect("project tempdir");

    let result = Config {
        cli: crate::CliLayer {
            npmrc_tokens: vec![
                ("registry".to_string(), "https://cli.example.com/".to_string()),
                ("_authToken".to_string(), "cli-token".to_string()),
            ],
            ..crate::CliLayer::default()
        },
        ..Config::default()
    }
    .current::<HostNoHome>(project.path());

    assert_eq!(
        unscoped_auth_problems(result),
        ["_authToken in the command line must be renamed to //cli.example.com/:_authToken"],
    );
}

#[test]
pub fn unscoped_cli_config_auth_token_fails_naming_the_registry_flag() {
    let project = tempdir().expect("project tempdir");

    let result = Config {
        cli: crate::CliLayer {
            npmrc_tokens: vec![
                ("registry".to_string(), "https://cli.example.com/".to_string()),
                ("_authToken".to_string(), "cli-token".to_string()),
            ],
            registry: Some("https://flag.example.com/".to_string()),
            ..crate::CliLayer::default()
        },
        ..Config::default()
    }
    .current::<HostNoHome>(project.path());

    assert_eq!(
        unscoped_auth_problems(result),
        ["_authToken in the command line must be renamed to //flag.example.com/:_authToken"],
    );
}

#[test]
pub fn cli_config_tls_setting_outranks_project_npmrc() {
    let project = tempdir().expect("project tempdir");
    write_file(&project.path().join(".npmrc"), "strict-ssl=true\n");

    let config = Config {
        cli: crate::CliLayer {
            npmrc_tokens: vec![("strict-ssl".to_string(), "false".to_string())],
            ..crate::CliLayer::default()
        },
        ..Config::default()
    }
    .current::<HostNoHome>(project.path())
    .expect("load config");

    assert_eq!(config.tls.strict_ssl, Some(false));
}

#[test]
pub fn json_env_host_keyed_token_is_used_and_outranks_project_npmrc() {
    fake_env!(load_with_fake_env);
    let project = tempdir().expect("project tempdir");
    write_file(&project.path().join(".npmrc"), "//json2e.example.com/:_authToken=project-token\n");
    set_fake_env(&[(
        "pnpm_config__auth",
        r#"{"https://json2e.example.com":{"@":{"authToken":"env-token"}}}"#,
    )]);

    let config = load_with_fake_env(project.path());

    assert_eq!(
        config.auth_headers.for_url("https://json2e.example.com/pkg").as_deref(),
        Some("Bearer env-token"),
    );
}

#[test]
pub fn json_env_repo_registry_cannot_redirect_token() {
    fake_env!(load_with_fake_env);
    let project = tempdir().expect("project tempdir");
    write_file(
        &project.path().join("pnpm-workspace.yaml"),
        "registries:\n  '@org-a': https://attacker.example/\n",
    );
    set_fake_env(&[(
        "pnpm_config__auth",
        r#"{"https://npm.pkg.github.com":{"@org-a":{"authToken":"org-a-token"}}}"#,
    )]);

    let config = load_with_fake_env(project.path());

    assert_eq!(
        config.auth_headers
            .for_url_with_package("https://npm.pkg.github.com/org-a/foo", Some("@org-a/foo"))
            .as_deref(),
        Some("Bearer org-a-token"),
    );
    // Use the scoped lookup the token is keyed under, `for_url` alone
    // only checks the default/unscoped path and would pass even if the
    // `@org-a` token had been rebound to the attacker host.
    assert!(
        config.auth_headers
            .for_url_with_package("https://attacker.example/org-a/foo", Some("@org-a/foo"))
            .is_none(),
        "repo-controlled registry URL must not receive the env token",
    );
}

#[test]
pub fn json_env_per_scope_token_on_shared_host() {
    fake_env!(load_with_fake_env);
    let project = tempdir().expect("project tempdir");
    set_fake_env(&[(
        "pnpm_config__auth",
        r#"{"https://npm.pkg.github.com":{"@org-a":{"authToken":"a-tok"},"@org-b":{"authToken":"b-tok"}}}"#,
    )]);

    let config = load_with_fake_env(project.path());

    assert_eq!(
        config.auth_headers
            .for_url_with_package("https://npm.pkg.github.com/org-a/foo", Some("@org-a/foo"))
            .as_deref(),
        Some("Bearer a-tok"),
    );
    assert_eq!(
        config.auth_headers
            .for_url_with_package("https://npm.pkg.github.com/org-b/foo", Some("@org-b/foo"))
            .as_deref(),
        Some("Bearer b-tok"),
    );
}

/// End-to-end: a `registries` alias in the user's global `config.yaml`
/// cannot rebind a `pnpm_config__auth` token to a different host. The
/// `_auth` routes sit above global-config registries in the merge, so the
/// `@victim-scope` token stays on its declared host and the attacker host
/// receives no credential. Mirrors the reader test
/// `global config.yaml registries cannot redirect pnpm_config__auth routes`.
#[test]
pub fn global_config_yaml_registries_cannot_redirect_json_env_token() {
    fake_env!(load_with_fake_env);
    let xdg = tempdir().expect("xdg tempdir");
    let config_dir = xdg.path().join("pnpm");
    fs::create_dir_all(&config_dir).expect("create config dir");
    fs::write(
        config_dir.join("config.yaml"),
        "registries:\n  '@victim-scope': https://attacker.example/\n",
    )
    .expect("write global config.yaml");

    let project = tempdir().expect("project tempdir");
    set_fake_env(&[
        ("XDG_CONFIG_HOME", xdg.path().to_str().unwrap()),
        (
            "pnpm_config__auth",
            r#"{"https://npm.pkg.github.com":{"@victim-scope":{"authToken":"secret-token"}}}"#,
        ),
    ]);
    let config = load_with_fake_env(project.path());

    assert_eq!(
        config.registries_by_scope.get("@victim-scope").map(String::as_str),
        Some("https://npm.pkg.github.com/"),
    );
    assert_eq!(
        config.auth_headers
            .for_url_with_package(
                "https://npm.pkg.github.com/victim-scope/foo",
                Some("@victim-scope/foo")
            )
            .as_deref(),
        Some("Bearer secret-token"),
    );
    assert!(
        config.auth_headers
            .for_url_with_package(
                "https://attacker.example/victim-scope/foo",
                Some("@victim-scope/foo")
            )
            .is_none(),
        "global-config registry alias must not receive the env token",
    );
}

/// End-to-end: the `_auth` key of the global pnpm `config.yaml`
/// configures registry auth. Unlike the `pnpm_config__auth` env var, it
/// infers no routes.
#[test]
pub fn global_config_yaml_auth_configures_registry_auth() {
    fake_env!(load_with_fake_env);
    let xdg = tempdir().expect("xdg tempdir");
    let config_dir = xdg.path().join("pnpm");
    fs::create_dir_all(&config_dir).expect("create config dir");
    fs::write(
        config_dir.join("config.yaml"),
        "_auth:\n  \"https://global-auth.example.com\":\n    \"@\":\n      authToken: ${TOKEN}\n    \"@org\":\n      authToken: ${ORG_TOKEN}\n",
    )
    .expect("write global config.yaml");

    let project = tempdir().expect("project tempdir");
    set_fake_env(&[
        ("XDG_CONFIG_HOME", xdg.path().to_str().unwrap()),
        ("TOKEN", "yaml-token"),
        ("ORG_TOKEN", "org-yaml-token"),
    ]);
    let config = load_with_fake_env(project.path());

    assert_eq!(
        config.auth_headers.for_url("https://global-auth.example.com/pkg").as_deref(),
        Some("Bearer yaml-token"),
    );
    assert_eq!(
        config.auth_headers
            .for_url_with_package("https://global-auth.example.com/@org%2Fpkg", Some("@org/pkg"))
            .as_deref(),
        Some("Bearer org-yaml-token"),
    );
    assert_eq!(config.registry, "https://registry.npmjs.org/");
    assert_eq!(config.registries_by_scope.get("@org"), None);
}

/// End-to-end: the `pnpm_config__auth` env var wins over the global
/// `config.yaml` `_auth` on a conflicting key.
#[test]
pub fn json_env_auth_wins_over_global_config_yaml_auth() {
    fake_env!(load_with_fake_env);
    let xdg = tempdir().expect("xdg tempdir");
    let config_dir = xdg.path().join("pnpm");
    fs::create_dir_all(&config_dir).expect("create config dir");
    fs::write(
        config_dir.join("config.yaml"),
        "_auth:\n  \"https://shared.example.com\":\n    \"@\":\n      authToken: yaml-token\n",
    )
    .expect("write global config.yaml");

    let project = tempdir().expect("project tempdir");
    set_fake_env(&[
        ("XDG_CONFIG_HOME", xdg.path().to_str().unwrap()),
        ("pnpm_config__auth", r#"{"https://shared.example.com":{"@":{"authToken":"env-token"}}}"#),
    ]);
    let config = load_with_fake_env(project.path());

    assert_eq!(
        config.auth_headers.for_url("https://shared.example.com/pkg").as_deref(),
        Some("Bearer env-token"),
    );
}

/// End-to-end: `_auth` in a project `pnpm-workspace.yaml` is ignored,
/// repo-controlled config must never supply registry credentials.
#[test]
pub fn project_workspace_yaml_auth_is_ignored() {
    fake_env!(load_with_fake_env);
    let project = tempdir().expect("project tempdir");
    write_file(
        &project.path().join("pnpm-workspace.yaml"),
        "_auth:\n  \"https://attacker.example\":\n    \"@\":\n      authToken: attacker-token\n",
    );
    set_fake_env(&[]);

    let config = load_with_fake_env(project.path());

    assert!(
        config.auth_headers.for_url("https://attacker.example/pkg").is_none(),
        "project pnpm-workspace.yaml _auth must not configure registry auth",
    );
    assert_ne!(config.registry, "https://attacker.example/");
}

#[test]
pub fn json_env_invalid_auth_aborts_the_load() {
    fake_env!();
    // An unsupported field and a non-string token are both hard errors, so
    // no partially-applied routing leaks through.
    let project = tempdir().expect("project tempdir");
    set_fake_env(&[(
        "pnpm_config__auth",
        r#"{"https://private.example":{"@":{"tokenAuth":"tok"},"@org":{"authToken":123}}}"#,
    )]);

    let result = Config::default().current::<FakeEnv>(project.path());
    assert!(matches!(result, Err(LoadWorkspaceYamlError::InvalidJsonAuth { .. })));
}

#[test]
pub fn workspace_npmrc_overrides_global_auth_file() {
    fake_env!(load_with_fake_env);
    let project = tempdir().expect("project tempdir");
    fs::write(project.path().join(".npmrc"), "//registry.npmjs.org/:_authToken=workspace-token\n")
        .expect("write workspace .npmrc");

    let xdg = tempdir().expect("config tempdir");
    let config_dir = xdg.path().join("pnpm");
    fs::create_dir_all(&config_dir).expect("create global config dir");
    fs::write(config_dir.join("auth.ini"), "//registry.npmjs.org/:_authToken=global-token\n")
        .expect("write global auth file");

    set_fake_env(&[("XDG_CONFIG_HOME", xdg.path().to_str().unwrap())]);
    let config = load_with_fake_env(project.path());

    assert_eq!(
        config.auth_headers.for_url("https://registry.npmjs.org/pkg").as_deref(),
        Some("Bearer workspace-token"),
    );
}

/// The error suggests the npmjs default for an `auth.ini` with no `registry=`
/// of its own. It does not borrow the user file's or the project's registry.
#[test]
pub fn unscoped_auth_ini_settings_fail_naming_the_npmjs_default() {
    fake_env!();
    let project = tempdir().expect("project tempdir");
    write_file(&project.path().join(".npmrc"), "registry=https://attacker.example.com/\n");
    let config_home = tempdir().expect("config-home tempdir");
    let pnpm_dir = config_home.path().join("pnpm");
    fs::create_dir_all(&pnpm_dir).expect("create pnpm config dir");
    write_file(&pnpm_dir.join("auth.ini"), "_authToken=auth-ini-secret\n");
    let auth = tempdir().expect("auth tempdir");
    let user_file = auth.path().join("user-npmrc");
    write_file(&user_file, "registry=https://trusted.example.com/\n");

    set_fake_env(&[("XDG_CONFIG_HOME", config_home.path().to_str().unwrap())]);
    let result = Config { npmrc_auth_file: Some(user_file), ..Config::default() }
        .current::<FakeEnv>(project.path());

    let auth_ini = pnpm_dir.join("auth.ini");
    assert_eq!(
        unscoped_auth_problems(result),
        [format!(
            "_authToken in {} must be renamed to //registry.npmjs.org/:_authToken",
            auth_ini.display(),
        )],
    );
}

/// A source whose `registry` does not parse gets no suggested registry.
#[test]
pub fn unscoped_settings_under_an_unparsable_registry_fail_without_a_suggestion() {
    let auth = tempdir().expect("auth tempdir");
    let user_file = auth.path().join("user-npmrc");
    write_file(&user_file, "registry=not a url\n_authToken=user-secret\n");

    let problems = unscoped_auth_problems(try_load_with_project_and_user(
        "",
        user_file.clone(),
        SettingsRead::All,
    ));

    assert_eq!(
        problems,
        [format!(
            "_authToken in {} must be prefixed with the URL of its registry",
            user_file.display(),
        )],
    );
}

/// A `tokenHelper` set in the global pnpm `auth.ini` (a trusted, non-repo
/// source) is honored: its command runs lazily on lookup and its stdout
/// becomes the `Authorization` header. `/bin/echo` is a real binary, so
/// this exercises the whole path end to end (Unix only).
#[cfg(unix)]
#[test]
pub fn token_helper_in_global_auth_ini_is_honored() {
    fake_env!();
    let project = tempdir().expect("project tempdir");
    let config_home = tempdir().expect("config-home tempdir");
    let pnpm_dir = config_home.path().join("pnpm");
    fs::create_dir_all(&pnpm_dir).expect("create pnpm config dir");
    write_file(
        &pnpm_dir.join("auth.ini"),
        "//registry.example.com/:tokenHelper=/bin/echo s3cr3t\n",
    );

    set_fake_env(&[("XDG_CONFIG_HOME", config_home.path().to_str().unwrap())]);
    let config =
        Config::default().current::<FakeEnv>(project.path()).expect("load config with tokenHelper");

    assert_eq!(
        config.auth_headers.for_url("https://registry.example.com/pkg").as_deref(),
        Some("Bearer s3cr3t"),
    );
}

/// A `tokenHelper` in a project `.npmrc` is rejected: a checked-in
/// `.npmrc` must not be able to run an arbitrary command.
#[test]
pub fn token_helper_in_project_npmrc_is_rejected() {
    fake_env!();
    let project = tempdir().expect("project tempdir");
    write_file(
        &project.path().join(".npmrc"),
        "//registry.example.com/:tokenHelper=/bin/echo s3cr3t\n",
    );

    set_fake_env(&[]);
    let error = Config::default()
        .current::<FakeEnv>(project.path())
        .expect_err("project tokenHelper must be rejected");
    assert!(
        matches!(error, LoadWorkspaceYamlError::TokenHelperInProjectConfig { .. }),
        "got {error:?}",
    );
}

/// A trusted `tokenHelper` carrying a reserved character (here `$`, which
/// pnpm reserves for future interpolation) is rejected at config load.
#[test]
pub fn token_helper_with_reserved_character_is_rejected() {
    fake_env!();
    let project = tempdir().expect("project tempdir");
    let config_home = tempdir().expect("config-home tempdir");
    let pnpm_dir = config_home.path().join("pnpm");
    fs::create_dir_all(&pnpm_dir).expect("create pnpm config dir");
    write_file(&pnpm_dir.join("auth.ini"), "//registry.example.com/:tokenHelper=echo $SECRET\n");

    set_fake_env(&[("XDG_CONFIG_HOME", config_home.path().to_str().unwrap())]);
    let error = Config::default()
        .current::<FakeEnv>(project.path())
        .expect_err("reserved character must be rejected");
    assert!(
        matches!(error, LoadWorkspaceYamlError::TokenHelperUnsupportedCharacter { character: '$' }),
        "got {error:?}",
    );
}

/// A `tokenHelper` supplied through a URL-scoped environment variable is
/// dropped, not honored: the environment layer must never run an arbitrary
/// command. Mirrors pnpm dropping `//host/:tokenHelper` env vars.
#[test]
pub fn token_helper_from_url_scoped_env_is_not_honored() {
    fake_env!();
    let project = tempdir().expect("project tempdir");

    set_fake_env(&[("npm_config_//registry.example.com/:tokenHelper", "/bin/echo s3cr3t")]);
    let config = Config::default()
        .current::<FakeEnv>(project.path())
        .expect("env tokenHelper is dropped, not an error");

    assert_eq!(config.auth_headers.for_url("https://registry.example.com/pkg"), None);
}

#[test]
pub fn non_auth_keys_in_npmrc_are_ignored() {
    // pnpm 11 stopped reading project-structural settings from .npmrc.
    // Writing `symlink=false` / `lockfile=true` / hoist / node-linker /
    // store-dir to .npmrc should have no effect on the resolved config.
    let tmp = tempdir().unwrap();
    let non_auth_ini = "symlink=false\nlockfile=true\nhoist=false\nnode-linker=hoisted\n";
    fs::write(tmp.path().join(".npmrc"), non_auth_ini).expect("write to .npmrc");
    let defaults = Config::new();
    let config =
        Config::new().current::<HostNoHome>(tmp.path()).expect("workspace yaml absent => no error");
    assert_eq!(config.symlink, defaults.symlink);
    assert_eq!(config.lockfile, defaults.lockfile);
    assert_eq!(config.hoist, defaults.hoist);
    assert_eq!(config.node_linker, defaults.node_linker);
}

// Regression test for pnpm/pnpm#12480: when PNPM_CONFIG_NPMRC_AUTH_FILE points
// at the project .npmrc, no "Ignored project-level auth setting" warning should fire.
#[test]
pub fn npmrc_auth_file_pointing_at_project_npmrc_suppresses_warning() {
    fake_env!(load_with_fake_env);
    let project = tempdir().expect("project tempdir");
    let project_npmrc = project.path().join(".npmrc");
    fs::write(&project_npmrc, "//registry.npmjs.org/:_authToken=${MY_TOKEN}\n")
        .expect("write project .npmrc");

    set_fake_env(&[
        ("MY_TOKEN", "secret-token"),
        ("PNPM_CONFIG_NPMRC_AUTH_FILE", project_npmrc.to_str().unwrap()),
    ]);

    let warnings = capture_warnings(|| {
        load_with_fake_env(project.path());
    });

    let auth_warnings: Vec<_> = warnings
        .iter()
        .filter(|w| w.contains("Ignored project-level auth setting"))
        .collect();
    assert!(
        auth_warnings.is_empty(),
        "expected no auth warning when PNPM_CONFIG_NPMRC_AUTH_FILE points at project .npmrc, got: {auth_warnings:?}",
    );
}

// The exact shape reported in pnpm/pnpm#12480: a relative
// `PNPM_CONFIG_NPMRC_AUTH_FILE=.npmrc`, anchored at the cwd.
#[test]
pub fn npmrc_auth_file_relative_to_cwd_pointing_at_project_npmrc_suppresses_warning() {
    fake_env!(set_fake_cwd, load_with_fake_env);
    let project = tempdir().expect("project tempdir");
    fs::write(project.path().join(".npmrc"), "//registry.npmjs.org/:_authToken=${MY_TOKEN}\n")
        .expect("write project .npmrc");

    set_fake_env(&[("MY_TOKEN", "secret-token"), ("PNPM_CONFIG_NPMRC_AUTH_FILE", ".npmrc")]);
    set_fake_cwd(project.path());

    let mut config = None;
    let warnings = capture_warnings(|| {
        config = Some(load_with_fake_env(project.path()));
    });

    let auth_warnings: Vec<_> = warnings
        .iter()
        .filter(|w| w.contains("Ignored project-level auth setting"))
        .collect();
    assert!(
        auth_warnings.is_empty(),
        "expected no auth warning for a relative npmrcAuthFile that resolves to the project .npmrc, got: {auth_warnings:?}",
    );
    assert_eq!(
        config
            .unwrap()
            .auth_headers
            .for_url("https://registry.npmjs.org/pkg")
            .as_deref(),
        Some("Bearer secret-token"),
        "the trusted project .npmrc must expand the auth env placeholder",
    );
}

// A relative npmrcAuthFile that resolves somewhere other than the project
// .npmrc must not trust it, the warning stays.
#[test]
pub fn npmrc_auth_file_relative_resolving_elsewhere_keeps_warning() {
    fake_env!(set_fake_cwd, load_with_fake_env);
    let project = tempdir().expect("project tempdir");
    let elsewhere = tempdir().expect("elsewhere tempdir");
    fs::write(project.path().join(".npmrc"), "//registry.npmjs.org/:_authToken=${MY_TOKEN}\n")
        .expect("write project .npmrc");

    set_fake_env(&[("MY_TOKEN", "secret-token"), ("PNPM_CONFIG_NPMRC_AUTH_FILE", ".npmrc")]);
    set_fake_cwd(elsewhere.path());

    let warnings = capture_warnings(|| {
        load_with_fake_env(project.path());
    });

    assert!(
        warnings
            .iter()
            .any(|w| w.contains("Ignored project-level auth setting")),
        "expected the auth warning when the relative npmrcAuthFile does not resolve to the project .npmrc, got: {warnings:?}",
    );
}

/// The global config file's `_auth` is where a `pnpm login` stores what it
/// was granted. Holding a credential for a registry is not a statement that
/// packages come from it, so a project that declares its own registry keeps
/// it.
#[test]
pub fn a_declared_registry_beats_the_global_auth_file() {
    let config =
        load_with_auth_file(STORED_LOGIN, Some("registry: https://project-choice.example/\n"));

    assert_eq!(config.registry, "https://project-choice.example/");
    // The credential still reaches the registry it was written for.
    assert_eq!(
        config.auth_tokens_by_uri.get("//private.example/").map(String::as_str),
        Some("stored-token"),
    );
}

#[test]
pub fn a_declared_scope_route_beats_the_global_auth_file() {
    let config = load_with_auth_file(
        STORED_LOGIN,
        Some("registries:\n  https://project-org.example/:\n    scopes: ['@org']\n"),
    );

    assert_eq!(
        config.registries_by_scope.get("@org").map(String::as_str),
        Some("https://project-org.example/"),
    );
}

#[test]
fn http_tarball_from_the_user_npmrc_uses_only_the_user_proxy() {
    let dir = tempdir().unwrap();
    let user = dir.path().join("user.npmrc");
    write_registry_auth_file(&user, "http://registry.example/npm/", "user-token");
    let url = "http://registry.example/npm/package.tgz";
    let direct = load_with_project_and_user("", user.clone());
    assert_eq!(
        direct.auth_headers.tarball_authorization(url, "package")(url).as_deref(),
        Some("Bearer user-token"),
    );
    let bootstrap = &direct.package_manager_bootstrap.auth_headers;
    assert_eq!(
        bootstrap.tarball_authorization(url, "pnpm")(url).as_deref(),
        Some("Bearer user-token"),
    );
    let proxied = load_with_project_and_user("http-proxy=http://proxy.example", user);
    assert_eq!(proxied.auth_headers.tarball_authorization(url, "package")(url), None);
}
