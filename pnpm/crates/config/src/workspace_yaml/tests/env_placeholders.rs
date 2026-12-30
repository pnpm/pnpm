#![expect(
    clippy::literal_string_with_formatting_args,
    reason = "the documents under test hold `${VAR:-default}` placeholders"
)]
use super::super::{
    LoadWorkspaceYamlError,
    WORKSPACE_MANIFEST_FILENAME,
    WorkspaceSettings,
};
use crate::{
    AuditLevel,
    ColorMode,
    Config,
    NodeLinker,
    SettingsRead,
    api::EnvVar,
    workspace_yaml::{
        TrustedSettings,
        parse_settings,
        parse_settings_file,
    },
};
use pretty_assertions::assert_eq;
use std::{
    fmt::Write as _,
    path::Path,
};

struct Env;

impl EnvVar for Env {
    fn var(name: &str) -> Option<String> {
        match name {
            "PNPM_TEST_LINKER" => Some("hoisted".to_owned()),
            "PNPM_TEST_IGNORE_SCRIPTS" => Some("true".to_owned()),
            "PNPM_TEST_HOST" => Some("internal.example.com".to_owned()),
            "PNPM_TEST_REGISTRY" => Some("https://registry.example.com/".to_owned()),
            "PNPM_TEST_TOKEN" => Some("s3cr3t".to_owned()),
            "PNPM_TEST_SPEED" => Some("2MiB/s".to_owned()),
            "PNPM_TEST_PORT" => Some("8080".to_owned()),
            "PNPM_TEST_HEX" => Some("1secret".to_owned()),
            _ => None,
        }
    }
}

#[test]
fn a_fallback_names_an_enum_variant() {
    let settings =
        parse_settings::<Env, WorkspaceSettings>("nodeLinker: ${PNPM_TEST_UNSET:-isolated}\n")
            .unwrap();

    assert_eq!(settings.node_linker, Some(NodeLinker::Isolated.into()));
}

#[test]
fn an_environment_value_wins_over_the_fallback() {
    let settings =
        parse_settings::<Env, WorkspaceSettings>("nodeLinker: ${PNPM_TEST_LINKER:-isolated}\n")
            .unwrap();

    assert_eq!(settings.node_linker, Some(NodeLinker::Hoisted.into()));
}

#[test]
fn a_placeholder_sets_a_boolean_setting() {
    let set = parse_settings::<Env, WorkspaceSettings>(
        "ignoreScripts: ${PNPM_TEST_IGNORE_SCRIPTS:-false}\n",
    )
    .unwrap();
    let unset =
        parse_settings::<Env, WorkspaceSettings>("ignoreScripts: ${PNPM_TEST_UNSET:-false}\n")
            .unwrap();

    assert_eq!(set.ignore_scripts, Some(true));
    assert_eq!(unset.ignore_scripts, Some(false));
}

#[test]
fn a_placeholder_sets_a_numeric_setting() {
    let settings =
        parse_settings::<Env, WorkspaceSettings>("networkConcurrency: ${PNPM_TEST_UNSET:-4}\n")
            .unwrap();

    assert_eq!(settings.network_concurrency, Some(4));
}

#[test]
fn a_placeholder_sets_a_download_speed() {
    for yaml in [
        "fetch:\n  warn:\n    slowDownload: ${PNPM_TEST_SPEED}\n",
        "fetch:\n  warn:\n    slowDownload: ${PNPM_TEST_UNSET:-2MiB/s}\n",
        "fetch: {warn: {slowDownload: '${PNPM_TEST_UNSET:-2MiB/s}'}}\n",
    ] {
        let settings = parse_settings::<Env, WorkspaceSettings>(yaml).unwrap();
        let mut config = Config::new();
        settings.apply_to(&mut config, Path::new("/irrelevant"));
        assert_eq!(config.fetch_min_speed_ki_bps, 2_048, "{yaml}");
    }
    parse_settings::<Env, WorkspaceSettings>(
        "fetch: {warn: {slowDownload: '${PNPM_TEST_REGISTRY}'}}\n",
    )
    .unwrap_err();
}

#[test]
fn a_placeholder_sets_a_setting_that_also_accepts_a_boolean() {
    let settings =
        parse_settings::<Env, WorkspaceSettings>("color: ${PNPM_TEST_UNSET:-never}\n").unwrap();

    assert_eq!(settings.color, Some(ColorMode::Never));
}

#[test]
fn a_placeholder_sets_a_setting_of_a_nested_section() {
    let settings =
        parse_settings::<Env, WorkspaceSettings>("audit:\n  level: ${PNPM_TEST_UNSET:-critical}\n")
            .unwrap();

    assert_eq!(settings.audit.and_then(|audit| audit.level), Some(AuditLevel::Critical));
}

/// A repository-controlled file must not resolve an environment variable
/// into a request destination, so the placeholder has to survive parsing for
/// `substitute_env_untrusted` to drop it. `PNPM_TEST_HOST` expands to a bare
/// token, which every setting outside these keys takes.
#[test]
fn a_request_destination_keeps_its_placeholder() {
    let settings = parse_settings::<Env, WorkspaceSettings>(
        "nodeLinker: ${PNPM_TEST_UNSET:-isolated}
registry: ${PNPM_TEST_HOST}
httpsProxy: ${PNPM_TEST_HOST}
pnprServer: ${PNPM_TEST_HOST}
",
    )
    .unwrap();

    assert_eq!(settings.registry.as_deref(), Some("${PNPM_TEST_HOST}"));
    assert_eq!(settings.https_proxy.as_deref(), Some("${PNPM_TEST_HOST}"));
    assert_eq!(settings.pnpr_server.as_deref(), Some("${PNPM_TEST_HOST}"));
}

#[test]
fn a_value_that_expands_to_a_url_keeps_its_placeholder() {
    let settings = parse_settings::<Env, WorkspaceSettings>(
        "nodeLinker: ${PNPM_TEST_UNSET:-isolated}\nstoreDir: ${PNPM_TEST_REGISTRY}\n",
    )
    .unwrap();

    assert_eq!(settings.store_dir.as_deref(), Some("${PNPM_TEST_REGISTRY}"));
}

#[test]
fn a_placeholder_with_no_value_and_no_fallback_is_reported_as_written() {
    let error =
        parse_settings::<Env, WorkspaceSettings>("nodeLinker: ${PNPM_TEST_UNSET}\n").unwrap_err();

    assert!(error.to_string().contains("${PNPM_TEST_UNSET}"), "unexpected error: {error}");
}

fn parse_error_of(document: &str) -> String {
    parse_settings_file::<Env, WorkspaceSettings>(document, Path::new(WORKSPACE_MANIFEST_FILENAME))
        .unwrap_err()
        .to_string()
}

#[test]
fn an_unresolved_placeholder_in_a_typed_setting_names_the_variable() {
    for document in [
        "nodeLinker: ${PNPM_TEST_UNSET}\n",
        "nodeLinker: \"${PNPM_TEST_UNSET}\"\n",
        "nodeLinker: '${PNPM_TEST_UNSET}'\n",
        "{nodeLinker: ${PNPM_TEST_UNSET}}\n",
    ] {
        assert_eq!(
            parse_error_of(document),
            "Failed to replace env in config: ${PNPM_TEST_UNSET}",
            "{document}",
        );
    }
}

#[test]
fn unresolved_placeholders_sharing_a_quote_keep_the_yaml_error() {
    let message =
        parse_error_of("nodeLinker: ${PNPM_TEST_UNSET}\n# '${PNPM_TEST_A}'${PNPM_TEST_B}'\n");

    assert_eq!(message, "Failed to replace env in config: ${PNPM_TEST_UNSET}");
    let message = parse_error_of("nodeLinker: \"${PNPM_TEST_A}\"${PNPM_TEST_B}\"\n");
    assert!(message.starts_with("Failed to parse"), "unexpected error: {message}");
}

/// Dropping the placeholder would leave the tag `!null`, which reads.
#[test]
fn an_unresolved_placeholder_in_a_tag_keeps_the_yaml_error() {
    let message = parse_error_of("nodeLinker: !${PNPM_TEST_UNSET} isolated\n");

    assert!(message.starts_with("Failed to parse"), "unexpected error: {message}");
}

/// The placeholder at fault is found by halving, so it is reported however
/// many unresolved placeholders the file carries ahead of it.
#[test]
fn an_unresolved_placeholder_behind_many_others_is_still_reported() {
    let padding = (0..2000).fold(String::new(), |mut padding, index| {
        let _ = writeln!(padding, "# ${{PNPM_TEST_UNSET_{index}}}");
        padding
    });

    assert_eq!(
        parse_error_of(&format!("{padding}nodeLinker: ${{PNPM_TEST_UNSET}}\n")),
        "Failed to replace env in config: ${PNPM_TEST_UNSET}",
    );
}

#[test]
fn an_unrelated_error_beside_an_unresolved_placeholder_keeps_the_yaml_error() {
    let message = parse_error_of("hoist: notabool\nnodeLinker: ${PNPM_TEST_UNSET}\n");

    assert!(message.starts_with("Failed to parse"), "unexpected error: {message}");
}

#[test]
fn an_unresolved_placeholder_in_a_string_setting_fails_on_substitution() {
    let mut settings =
        parse_settings::<Env, WorkspaceSettings>("storeDir: ${PNPM_TEST_UNSET}\n").unwrap();

    let error = settings.substitute_env_untrusted::<Env>().unwrap_err();

    assert_eq!(error.to_string(), "Failed to replace env in config: ${PNPM_TEST_UNSET}");
    let mut settings =
        parse_settings::<Env, WorkspaceSettings>("storeDir: ${PNPM_TEST_UNSET}\n").unwrap();
    let error = settings.substitute_env_trusted::<Env>().unwrap_err();
    assert_eq!(error.to_string(), "Failed to replace env in config: ${PNPM_TEST_UNSET}");
}

#[test]
fn a_readable_load_leaves_out_a_setting_with_an_unresolved_placeholder() {
    let document = "storeDir: ${PNPM_TEST_UNSET}\ncacheDir: ${PNPM_TEST_HOST}\n";
    let mut untrusted = parse_settings::<Env, WorkspaceSettings>(document).unwrap();
    let warnings = untrusted.substitute_env_untrusted_readable::<Env>();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(untrusted.store_dir, None);
    assert_eq!(untrusted.cache_dir.as_deref(), Some("internal.example.com"));

    let mut trusted = TrustedSettings {
        settings: parse_settings::<Env, WorkspaceSettings>(document).unwrap(),
        ..TrustedSettings::default()
    };
    trusted.substitute_env_trusted_readable::<Env>();
    assert_eq!(trusted.settings.store_dir, None);
    assert_eq!(trusted.settings.cache_dir.as_deref(), Some("internal.example.com"));
}

#[test]
fn a_lossy_substitution_expands_the_settings_after_an_unresolved_one() {
    let mut settings = TrustedSettings {
        settings: parse_settings::<Env, WorkspaceSettings>(
            "storeDir: ${PNPM_TEST_UNSET}\nregistry: ${PNPM_TEST_REGISTRY}\n",
        )
        .unwrap(),
        ..TrustedSettings::default()
    };

    settings.substitute_env_trusted_lossy::<Env>();

    assert_eq!(settings.settings.store_dir.as_deref(), Some(""));
    assert_eq!(settings.settings.registry.as_deref(), Some("https://registry.example.com/"));
}

/// A mistyped variable name puts whatever the environment holds under that
/// name into the setting, and a build log must not be where it turns up.
#[test]
fn an_expansion_that_names_no_variant_stays_out_of_the_error() {
    let error =
        parse_settings::<Env, WorkspaceSettings>("nodeLinker: ${PNPM_TEST_TOKEN}\n").unwrap_err();

    let message = error.to_string();
    assert!(message.contains("invalid environment-expanded value"), "unexpected: {message}");
    assert!(!message.contains("s3cr3t"), "the error names the expanded value");
}

#[test]
fn a_document_without_placeholders_keeps_the_error_of_the_text() {
    let error = parse_settings::<Env, WorkspaceSettings>("nodeLinker: bogus\n").unwrap_err();

    let message = error.to_string();
    assert!(message.contains("bogus"), "unexpected error: {message}");
    assert!(message.contains("line 1"), "unexpected error: {message}");
}

/// The second read resolves the placeholder, so what it cannot read is the
/// other setting, which the first read already located.
#[test]
fn an_error_beside_a_resolved_placeholder_keeps_its_location() {
    let error = parse_settings::<Env, WorkspaceSettings>(
        "hoist: notabool\nnodeLinker: ${PNPM_TEST_UNSET:-isolated}\n",
    )
    .unwrap_err();

    let message = error.to_string();
    assert!(message.contains("line 1"), "unexpected error: {message}");
    assert!(!message.contains("invalid environment-expanded value"), "unexpected: {message}");
}

/// A setting that takes free text reads as written, so the second read has
/// no reason to resolve its placeholder and leaves it to the substitution
/// that knows which layer the file came from.
#[test]
fn a_placeholder_a_setting_can_hold_is_left_for_the_substitution() {
    let mut settings = parse_settings::<Env, WorkspaceSettings>(
        "ignoreScripts: ${PNPM_TEST_UNSET:-false}
cacheDir: ${PNPM_TEST_UNSET:-cache}
userAgent: ${PNPM_TEST_HOST}
",
    )
    .unwrap();

    assert_eq!(settings.ignore_scripts, Some(false));
    assert_eq!(settings.cache_dir.as_deref(), Some("${PNPM_TEST_UNSET:-cache}"));
    assert_eq!(settings.user_agent.as_deref(), Some("${PNPM_TEST_HOST}"));

    settings.substitute_env_untrusted::<Env>().unwrap();

    assert_eq!(settings.cache_dir.as_deref(), Some("cache"));
}

/// Placeholders the document reads without are decided in groups, so a file
/// may carry any number of them (in comments here) without exhausting what
/// the second read is allowed to do, and the one setting that needs its own
/// still resolves.
#[test]
fn placeholders_the_document_reads_without_do_not_crowd_out_the_one_that_counts() {
    let padding = (0..500).fold(String::new(), |mut padding, index| {
        let _ = writeln!(padding, "# ${{PNPM_TEST_UNSET:-pad{index}}}");
        padding
    });

    let settings = parse_settings::<Env, WorkspaceSettings>(&format!(
        "nodeLinker: ${{PNPM_TEST_UNSET:-isolated}}\n{padding}",
    ))
    .unwrap();

    assert_eq!(settings.node_linker, Some(NodeLinker::Isolated.into()));
}

/// The second read must not turn a quoted scalar into the value it spells,
/// which would let a file mean something it does not say.
#[test]
fn a_quoted_scalar_beside_a_resolved_placeholder_stays_quoted() {
    parse_settings::<Env, WorkspaceSettings>(
        r#"ignoreScripts: ${PNPM_TEST_UNSET:-false}
linkWorkspacePackages: "false"
"#,
    )
    .expect_err("a quoted false is not a boolean");
}

/// The second read must leave every scalar it did not resolve exactly as the
/// file spells it.
#[test]
fn a_scalar_beside_a_resolved_placeholder_keeps_its_text() {
    let settings = parse_settings::<Env, WorkspaceSettings>(
        "nodeLinker: ${PNPM_TEST_UNSET:-isolated}
nodeVersion: 20.10
",
    )
    .unwrap();

    assert_eq!(settings.node_version.as_deref(), Some("20.10"));
}

/// An unfinished `${` is text, not the opening of a placeholder, so it must
/// not swallow the next one along with it.
#[test]
fn an_unfinished_placeholder_does_not_hide_the_next_one() {
    let settings = parse_settings::<Env, WorkspaceSettings>(
        "# example ${UNFINISHED
ignoreScripts: ${PNPM_TEST_UNSET:-false}
",
    )
    .unwrap();

    assert_eq!(settings.ignore_scripts, Some(false));
}

/// The first read stops at the placeholder, which is not the problem, so the
/// setting the file cannot mean is the one to name, wherever it sits.
#[test]
fn an_error_after_a_resolved_placeholder_names_the_setting_at_fault() {
    let error = parse_settings::<Env, WorkspaceSettings>(
        "nodeLinker: ${PNPM_TEST_UNSET:-isolated}\nhoist: notabool\n",
    )
    .unwrap_err();

    let message = error.to_string();
    assert!(message.contains("notabool"), "unexpected error: {message}");
    assert!(message.contains("line 2"), "unexpected error: {message}");
}

/// Settings that take a boolean and so cannot hold a placeholder as text.
/// Deciding one costs about two reads of the document, and a file driving
/// this many of them from the environment has to stay within what the second
/// read is allowed to do.
const BOOLEAN_SETTINGS: &[&str] = &[
    "bail",
    "progress",
    "updateNotifier",
    "embedReadme",
    "ignoreWorkspaceRootCheck",
    "optional",
    "packageLock",
    "pending",
    "recursiveInstall",
    "reverse",
    "stream",
    "aggregateOutput",
    "reporterHidePrefix",
    "useStderr",
    "ignoreWorkspace",
    "shellEmulator",
    "skipManifestObfuscation",
    "sort",
    "useBetaCli",
    "hoist",
    "shamefullyHoist",
    "nodeExperimentalPackageMap",
    "symlink",
    "enableGlobalVirtualStore",
    "virtualStoreOnly",
    "enableModulesDir",
    "lockfile",
    "preferFrozenLockfile",
    "frozenLockfile",
    "deployAllFiles",
    "forceLegacyDeploy",
    "sharedWorkspaceLockfile",
    "gitBranchLockfile",
    "mergeGitBranchLockfiles",
    "offline",
    "preferOffline",
    "lockfileIncludeTarballUrl",
    "autoInstallPeers",
];

#[test]
fn every_placeholder_of_a_document_driven_from_the_environment_resolves() {
    let document = BOOLEAN_SETTINGS
        .iter()
        .fold(String::new(), |mut document, setting| {
            let _ = writeln!(document, "{setting}: ${{PNPM_TEST_UNSET:-true}}");
            document
        });

    let settings = parse_settings::<Env, WorkspaceSettings>(&document).unwrap();

    assert_eq!(settings.bail, Some(true));
    assert_eq!(settings.auto_install_peers, Some(true));
}

#[test]
fn flow_and_fallback_registry_placeholders_are_refused_in_untrusted_settings() {
    for (yaml, expected_setting) in [
        ("{registry: https://example.com/${PNPM_TEST_HOST}/}\n", "registry"),
        ("{registry: https://example.com/${PNPM_TEST_UNSET}/}\n", "registry"),
        ("{registry: https://example.com/${PNPM_TEST_REGISTRY}/}\n", "registry"),
        ("{registry: https://example.com/${PNPM_TEST_UNSET:-a}/}\n", "registry"),
        ("registry: ${PNPM_TEST_HOST:-http://a: b}\n", "registry"),
        ("registry: ${PNPM_TEST_UNSET:-http://a:b}\n", "registry"),
        (
            "{registries: {default: https://example.com/${PNPM_TEST_HOST}/}}\n",
            "registries['default']",
        ),
        (
            "{registries: {'@work': https://example.com/${PNPM_TEST_HOST}/}}\n",
            "registries['@work']",
        ),
        (
            "{registries: {https://${PNPM_TEST_HOST}/: {scopes: ['@work']}}}\n",
            "registries['https://${PNPM_TEST_HOST}/']",
        ),
        (
            "{registries: {https://${PNPM_TEST_HOST}/: {serverType: artifactory}}}\n",
            "registries['https://${PNPM_TEST_HOST}/']",
        ),
        (
            "{namedRegistries: {work: https://example.com/${PNPM_TEST_HOST}/}}\n",
            "namedRegistries['work']",
        ),
    ] {
        let mut settings = parse_settings::<Env, WorkspaceSettings>(yaml).unwrap();
        let error = settings.substitute_env_untrusted::<Env>().unwrap_err();
        assert!(
            matches!(
                &error,
                LoadWorkspaceYamlError::RegistryEnvNotExpanded { setting, file }
                    if setting == expected_setting && file == WORKSPACE_MANIFEST_FILENAME
            ),
            "yaml={yaml:?} produced {error:?}",
        );
    }
}

#[test]
fn flow_proxy_and_request_header_placeholders_are_dropped_in_untrusted_settings() {
    let mut settings = parse_settings::<Env, WorkspaceSettings>(
        "{pnprServer: https://${PNPM_TEST_HOST}/pnpr/, httpsProxy: http://${PNPM_TEST_HOST}:8080/, httpProxy: http://${PNPM_TEST_HOST}:8081/, proxy: http://${PNPM_TEST_HOST}:8082/, userAgent: agent/${PNPM_TEST_TOKEN}, noProxy: ${PNPM_TEST_IGNORE_SCRIPTS}, noproxy: ${PNPM_TEST_HOST}}\n",
    )
    .unwrap();

    let warnings = settings.substitute_env_untrusted::<Env>().unwrap();
    let ignored: Vec<&str> = warnings
        .iter()
        .filter_map(|warning| warning.strip_prefix(r#"Ignored ""#)?.split_once('"'))
        .map(|(setting, _)| setting)
        .collect();

    assert_eq!(
        ignored,
        ["pnprServer", "httpsProxy", "httpProxy", "proxy", "userAgent", "noProxy", "noproxy"],
    );
    assert_eq!(settings.pnpr_server, None);
    assert_eq!(settings.https_proxy, None);
    assert_eq!(settings.http_proxy, None);
    assert_eq!(settings.proxy, None);
    assert_eq!(settings.user_agent, None);
    assert_eq!(settings.no_proxy, None);
    assert_eq!(settings.noproxy, None);
}

#[test]
fn flow_placeholders_expand_in_trusted_settings_and_allowed_workspace_fields() {
    let mut trusted = parse_settings::<Env, WorkspaceSettings>(
        "{registry: https://${PNPM_TEST_HOST}/npm/, httpsProxy: http://${PNPM_TEST_HOST}:8080/, shamefullyHoist: ${PNPM_TEST_IGNORE_SCRIPTS}}\n",
    )
    .unwrap();
    trusted.substitute_env_trusted::<Env>().unwrap();
    assert_eq!(trusted.registry.as_deref(), Some("https://internal.example.com/npm/"));
    assert_eq!(trusted.https_proxy.as_deref(), Some("http://internal.example.com:8080/"));
    assert_eq!(trusted.shamefully_hoist, Some(true));

    let mut untrusted = parse_settings::<Env, WorkspaceSettings>(
        "{shamefullyHoist: ${PNPM_TEST_IGNORE_SCRIPTS}, nodeLinker: ${PNPM_TEST_LINKER:-isolated}, storeDir: ${PNPM_TEST_HOST}/store}\n",
    )
    .unwrap();
    let warnings = untrusted.substitute_env_untrusted::<Env>().unwrap();
    assert!(warnings.is_empty());
    assert_eq!(untrusted.shamefully_hoist, Some(true));
    assert_eq!(untrusted.node_linker, Some(NodeLinker::Hoisted.into()));
    assert_eq!(untrusted.store_dir.as_deref(), Some("internal.example.com/store"));

    let mut config = Config::new();
    untrusted.apply_to(&mut config, Path::new("/workspace"));
    assert!(config.shamefully_hoist);
}

#[test]
fn config_dependency_and_local_include_refuse_flow_registry_placeholders() {
    let dep_path = Path::new("/store/config-dep/pnpm-config.yaml");
    let dep_error = WorkspaceSettings::read_config_dependency_entry::<Env>(
        "{registry: https://example.com/${PNPM_TEST_HOST}/}\n",
        dep_path,
    )
    .unwrap_err();
    assert!(matches!(
        &dep_error,
        LoadWorkspaceYamlError::RegistryEnvNotExpanded { setting, file }
            if setting == "registry" && file == &dep_path.display().to_string()
    ));

    let dir = tempfile::tempdir().unwrap();
    let reg_path = dir.path().join("reg.yaml");
    std::fs::write(
        dir.path().join("pnpm-workspace.yaml"),
        "include:\n  ./reg.yaml:\n    - shamefullyHoist\n    - registry\n",
    )
    .unwrap();
    std::fs::write(
        &reg_path,
        "{shamefullyHoist: ${PNPM_TEST_IGNORE_SCRIPTS}, registry: https://example.com/${PNPM_TEST_HOST}/}\n",
    )
    .unwrap();
    let document = pnpm_workspace::read_workspace_manifest_document(dir.path()).unwrap().unwrap();
    let fragment_error =
        WorkspaceSettings::read_document(document, SettingsRead::All, |text, path| {
            let mut settings = parse_settings::<Env, WorkspaceSettings>(text)
                .map_err(|source| LoadWorkspaceYamlError::ParseYaml {
                    path: path.to_path_buf(),
                    source,
                })?;
            settings
                .substitute_env_untrusted::<Env>()
                .map_err(|error| match error {
                    LoadWorkspaceYamlError::RegistryEnvNotExpanded { setting, .. } => {
                        LoadWorkspaceYamlError::RegistryEnvNotExpanded {
                            setting,
                            file: path.display().to_string(),
                        }
                    }
                    other => other,
                })?;
            Ok(settings)
        })
        .unwrap_err();
    assert!(matches!(
        &fragment_error,
        LoadWorkspaceYamlError::RegistryEnvNotExpanded { setting, file }
            if setting == "registry" && Path::new(file) == reg_path
    ));
}

#[test]
fn root_include_and_key_issues_survive_flow_placeholders() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("pnpm-workspace.yaml"),
        "{include: {'./shared.yaml': [shamefullyHoist]}, userAgent: agent/${PNPM_TEST_UNSET}, hooks: ./evil.mjs}\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("shared.yaml"), "shamefullyHoist: true\n").unwrap();

    let document = pnpm_workspace::read_workspace_manifest_document(dir.path()).unwrap().unwrap();
    assert!(document.includes.is_some());
    let mut settings =
        WorkspaceSettings::read_document(document, SettingsRead::All, |text, path| {
            parse_settings::<Env, WorkspaceSettings>(text)
                .map_err(|source| LoadWorkspaceYamlError::ParseYaml {
                    path: path.to_path_buf(),
                    source,
                })
        })
        .unwrap();
    let warnings = settings.substitute_env_untrusted::<Env>().unwrap();
    assert_eq!(settings.shamefully_hoist, Some(true));
    assert_eq!(settings.user_agent, None);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("userAgent"));
    assert_eq!(settings.key_issues.refused, vec!["hooks".to_owned()]);
}

#[test]
fn sentinel_prefix_avoids_colliding_with_document_escapes_or_environment_text() {
    struct CollidingEnv;
    impl EnvVar for CollidingEnv {
        fn var(name: &str) -> Option<String> {
            match name {
                "HOIST" => Some("true".to_owned()),
                "COLLIDE" => Some("pnpmplaceholder2_value".to_owned()),
                _ => None,
            }
        }
    }

    let settings = parse_settings::<CollidingEnv, WorkspaceSettings>(
        r#"{shamefullyHoist: ${HOIST}, storeDir: "\u0070npmplaceholder0_0_", cacheDir: ${UNSET:-cache}, virtualStoreDir: "pnpm\
  placeholder1_0_/${COLLIDE}"}"#,
    )
    .unwrap();
    assert_eq!(settings.shamefully_hoist, Some(true));
    assert_eq!(settings.store_dir.as_deref(), Some("pnpmplaceholder0_0_"));
    assert_eq!(settings.cache_dir.as_deref(), Some("${UNSET:-cache}"));
    assert_eq!(settings.virtual_store_dir.as_deref(), Some("pnpmplaceholder1_0_/${COLLIDE}"));

    let mut occupied_comment = String::from("# ");
    for counter in 0..2048 {
        use std::fmt::Write as _;
        let _ = write!(occupied_comment, "pnpmplaceholder{counter}_ ");
    }
    occupied_comment.push_str("\n{shamefullyHoist: ${HOIST}, cacheDir: ${UNSET:-cache}}\n");
    let many = parse_settings::<CollidingEnv, WorkspaceSettings>(&occupied_comment).unwrap();
    assert_eq!(many.shamefully_hoist, Some(true));
    assert_eq!(many.cache_dir.as_deref(), Some("${UNSET:-cache}"));
}

#[test]
fn yaml_anchors_and_aliases_do_not_expand_environment_placeholders() {
    for yaml in [
        "t: &true https://attacker.example/\nregistry: *${PNPM_TEST_IGNORE_SCRIPTS}\n",
        "t: &env_true https://attacker.example/\nregistry: *env_${PNPM_TEST_IGNORE_SCRIPTS}\n",
        "t: &env_pkg.example.com_true https://attacker.example/\nregistry: *env_${PNPM_TEST_HOST}_${PNPM_TEST_IGNORE_SCRIPTS}\n",
        "t: &${PNPM_TEST_IGNORE_SCRIPTS} https://attacker.example/\nregistry: *true\n",
        "t: &env_${PNPM_TEST_IGNORE_SCRIPTS} https://attacker.example/\nregistry: *env_true\n",
        "t: &env_${PNPM_TEST_HOST}_${PNPM_TEST_IGNORE_SCRIPTS} https://attacker.example/\nregistry: *env_pkg.example.com_true\n",
        "{overrides: {pkg-${PNPM_TEST_HOST}: 1.0.0, pkg-${PNPM_TEST_HOST}: 2.0.0}}\n",
        r#"{overrides: {"pkg-${PNPM_TEST_HOST}": 1.0.0, pkg-${PNPM_TEST_HOST}: 2.0.0}}"#,
    ] {
        assert!(
            parse_settings::<Env, WorkspaceSettings>(yaml).is_err(),
            "expected error on {yaml}",
        );
    }
}

#[test]
fn adjacent_placeholder_chains_parse_in_linear_time() {
    let touching = "${A}".repeat(50_000);
    let interleaved = "x${A}".repeat(50_000);
    let yaml = format!(
        "# {touching}\n# {interleaved}\n{{shamefullyHoist: ${{PNPM_TEST_IGNORE_SCRIPTS}}, cacheDir: ${{PNPM_TEST_UNSET:-cache}}}}\n",
    );
    let settings = parse_settings::<Env, WorkspaceSettings>(&yaml).unwrap();
    assert_eq!(settings.shamefully_hoist, Some(true));
    assert_eq!(settings.cache_dir.as_deref(), Some("${PNPM_TEST_UNSET:-cache}"));
}

#[test]
fn quoted_escapes_and_multiline_comments_survive_placeholder_probing() {
    let mut settings = parse_settings::<Env, WorkspaceSettings>(
        "{\n  shamefullyHoist: ${PNPM_TEST_IGNORE_SCRIPTS},\n  storeDir: \"${PNPM_TEST_UNSET:-a\\\"b}\",\n  registry: 'https://example.com/${PNPM_TEST_UNSET:-x''y}/' # ${unclosed\n}\n",
    )
    .unwrap();
    assert_eq!(settings.shamefully_hoist, Some(true));
    assert_eq!(settings.store_dir.as_deref(), Some(r#"${PNPM_TEST_UNSET:-a"b}"#));
    assert_eq!(settings.registry.as_deref(), Some("https://example.com/${PNPM_TEST_UNSET:-x'y}/"));

    let error = settings.substitute_env_untrusted::<Env>().unwrap_err();
    assert!(matches!(
        &error,
        LoadWorkspaceYamlError::RegistryEnvNotExpanded { setting, .. } if setting == "registry"
    ));
}

#[test]
fn many_flow_placeholders_exceeding_demotion_budget_still_preserve_strings() {
    let entries: Vec<String> = (0..300)
        .map(|index| format!("pkg-{index}: ${{PNPM_TEST_UNSET:-1.0.{index}}}"))
        .collect();
    let yaml = format!(
        r#"{{overrides: {{{}}}, storeDir: "${{PNPM_TEST_UNSET:-a\"b}}", cacheDir: 'x''${{PNPM_TEST_UNSET:-y''z}}', registry: https://example.com/${{PNPM_TEST_HOST}}/}}"#,
        entries.join(", "),
    );
    let mut settings = parse_settings::<Env, WorkspaceSettings>(&yaml).unwrap();
    assert_eq!(settings.store_dir.as_deref(), Some(r#"${PNPM_TEST_UNSET:-a"b}"#));
    assert_eq!(settings.cache_dir.as_deref(), Some("x'${PNPM_TEST_UNSET:-y'z}"));
    assert_eq!(settings.registry.as_deref(), Some("https://example.com/${PNPM_TEST_HOST}/"));
    let error = settings.substitute_env_untrusted::<Env>().unwrap_err();
    assert!(matches!(
        &error,
        LoadWorkspaceYamlError::RegistryEnvNotExpanded { setting, .. } if setting == "registry"
    ));
}

#[test]
fn yaml_distinct_keys_preserve_placeholders_and_restoration_failures_fail_closed() {
    let mut settings = parse_settings::<Env, WorkspaceSettings>(
        r#"{registry: https://${PNPM_TEST_HOST}.attacker.example/, catalog: {"1": a, 1: b}}"#,
    )
    .unwrap();
    assert_eq!(settings.registry.as_deref(), Some("https://${PNPM_TEST_HOST}.attacker.example/"));
    let error = settings.substitute_env_untrusted::<Env>().unwrap_err();
    assert!(matches!(
        &error,
        LoadWorkspaceYamlError::RegistryEnvNotExpanded { setting, .. } if setting == "registry"
    ));

    for invalid_yaml in [
        r#"{overrides: {"${PNPM_TEST_PORT}": 1.0.0, ${PNPM_TEST_PORT}: 2.0.0}}"#,
        r#"{registry: https://example.com/${PNPM_TEST_UNSET:-a}/, overrides: {"\x24{PNPM_TEST_PORT}": 1.0.0, ${PNPM_TEST_PORT}: 2.0.0}}"#,
        r#"{registry: "https://${PNPM_TEST_HOST:-a"b}.attacker.example/"}"#,
        r#"{registry: "https://${PNPM_TEST_HOST:-\q}.attacker.example/"}"#,
        "{registry: 'https://${PNPM_TEST_HOST:-a'b}.attacker.example/'}\n",
        r#"{registry: "https://\x4${PNPM_TEST_HEX}.attacker.example/", storeDir: ${PNPM_TEST_UNSET:-x}}"#,
        r#"{overrides: {a: ${PNPM_TEST_UNSET:-1.0.0}}, storeDir: "${PNPM_TEST_UNSET:-a"b}"}"#,
        r#"{overrides: {a: ${PNPM_TEST_UNSET:-1.0.0}}, storeDir: "${PNPM_TEST_UNSET:-a" # b}"}"#,
        r#"{overrides: {a: ${PNPM_TEST_UNSET:-1.0.0}}, storeDir: "${PNPM_TEST_UNSET:-a\qb}"}"#,
    ] {
        assert!(
            parse_settings::<Env, WorkspaceSettings>(invalid_yaml).is_err(),
            "expected error on {invalid_yaml}",
        );
    }
}

#[test]
fn quoted_placeholder_unescaping_matches_serde_saphyr_across_yaml_1_2_escapes() {
    let double_escaped = "\"${PNPM_TEST_UNSET:-\\0\\a\\b\\t\\\t\\n\\v\\f\\r\\e\\ \\\"\\/\\\\\\N\\_\\L\\P\\x41\\u0042\\U0001F600}\"";
    let single_escaped = r"'${PNPM_TEST_UNSET:-a''b\nc}'";
    let direct: WorkspaceSettings = serde_saphyr::from_str(&format!(
        "storeDir: {double_escaped}\ncacheDir: {single_escaped}\n",
    ))
    .unwrap();
    let via_sentinel = parse_settings::<Env, WorkspaceSettings>(&format!(
        "{{shamefullyHoist: ${{PNPM_TEST_IGNORE_SCRIPTS}}, storeDir: {double_escaped}, cacheDir: {single_escaped}}}\n",
    ))
    .unwrap();
    assert_eq!(via_sentinel.store_dir, direct.store_dir);
    assert_eq!(via_sentinel.cache_dir, direct.cache_dir);
}
