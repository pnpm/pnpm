use super::super::{
    WORKSPACE_MANIFEST_FILENAME,
    WorkspaceSettings,
    registries::RegistryEntry,
};
use crate::{
    CatalogMode,
    Config,
    HoistingLimits,
    LinkWorkspacePackages,
    api::EnvVar,
};
use pnpm_store_dir::StoreDir;
use pretty_assertions::assert_eq;
use std::path::Path;

/// `scope` is a valid key in the global `config.yaml` (pnpm's
/// `isConfigFileKey` accepts it), so it must survive the workspace-only
/// stripping that runs on that file.
#[test]
fn scope_survives_workspace_only_field_clearing() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(crate::GLOBAL_CONFIG_YAML_FILENAME), "scope: '@from-global'\n")
        .unwrap();
    let settings = crate::TrustedSettings::load_global(dir.path()).unwrap().unwrap();
    assert_eq!(settings.machine.scope.as_deref(), Some("@from-global"));
}

/// A double-quoted key may spell a machine setting with escape sequences, so
/// the global file is read for the machine settings whenever it could.
#[test]
fn an_escaped_machine_setting_key_is_read() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(crate::GLOBAL_CONFIG_YAML_FILENAME), "\"\\u0063i\": true\n")
        .unwrap();
    let settings = crate::TrustedSettings::load_global(dir.path()).unwrap().unwrap();
    assert_eq!(settings.machine.ci, Some(true));
}

/// The workspace-structural keys are parsed so `pnpm config get` / `list`
/// can show them, but only from the workspace yaml: the global `config.yaml`
/// refuses them.
#[test]
fn structural_keys_are_parsed_and_are_workspace_only() {
    let yaml = "
packages: ['.']
catalog:
  react: ^19.0.0
catalogs:
  react17:
    react: ^17.0.0
";
    let mut settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(settings.packages.as_deref(), Some(&[".".to_owned()][..]));
    assert_eq!(
        settings.catalog
            .as_ref()
            .map(pnpm_workspace::map_settings::DefaultCatalog::entries)
            .and_then(|entries| entries.get("react"))
            .map(String::as_str),
        Some("^19.0.0"),
    );
    assert_eq!(
        settings.catalogs
            .as_ref()
            .and_then(|c| c.get("react17"))
            .map(pnpm_workspace::map_settings::NamedCatalog::entries)
            .and_then(|c| c.get("react"))
            .map(String::as_str),
        Some("^17.0.0"),
    );

    settings.clear_workspace_only_fields();
    assert_eq!(settings, WorkspaceSettings::default());
}

/// Env-var placeholders inside workspace request destinations are ignored so
/// repository-controlled config cannot smuggle victim environment
/// values into outbound requests.
#[test]
fn ignores_env_vars_inside_workspace_request_destination_values() {
    let yaml = r"
pnprServer: https://${WORK_HOST}/pnpr/
httpsProxy: http://${WORK_HOST}:8080/
httpProxy: http://${WORK_HOST}:8081/
noProxy: ${WORK_HOST}
proxy: http://${WORK_HOST}:8082/
noproxy: ${WORK_HOST}
userAgent: agent/${WORK_HOST}
registries:
  https://safe.example.com/npm/: { scopes: ['@safe'] }
  'https://registry.example.com/${/npm/': { prefix: literal }
  https://registry.example.com/npm/: { prefix: stable }
";
    let mut settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    let warnings = settings.substitute_env_untrusted::<EnvWithWorkHost>().unwrap();
    let ignored: Vec<&str> = warnings
        .iter()
        .map(|warning| {
            warning
                .strip_prefix(r#"Ignored ""#)
                .and_then(|rest| rest.split_once('"'))
                .map(|(setting, _)| setting)
                .expect("an ignored-setting warning")
        })
        .collect();
    assert_eq!(
        ignored,
        ["pnprServer", "httpsProxy", "httpProxy", "proxy", "userAgent", "noProxy", "noproxy",],
    );
    let mut config = Config::new();
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert_eq!(config.pnpr_server, None);
    assert_eq!(config.registry, "https://registry.npmjs.org/");
    assert_eq!(config.proxy, pnpm_network::ProxyConfig::default());
    assert_eq!(
        config.registries_by_scope.get("@safe").map(String::as_str),
        Some("https://safe.example.com/npm/"),
    );
    assert_eq!(
        config.registries_by_prefix.get("stable").map(String::as_str),
        Some("https://registry.example.com/npm/"),
    );
    assert_eq!(
        config.registries_by_prefix.get("literal").map(String::as_str),
        Some("https://registry.example.com/${/npm/"),
    );
}

/// Dropping a registry URL would resolve the packages it serves from another
/// registry.
/// <https://github.com/pnpm/pnpm/issues/17762>
#[test]
fn refuses_env_vars_inside_workspace_registry_routes() {
    for (yaml, expected_setting) in [
        ("registry: https://${WORK_HOST}/npm/\n", "registry"),
        ("registries:\n  default: https://${WORK_HOST}/npm/\n", "registries['default']"),
        (
            "registries:\n  https://${WORK_HOST}/:\n    serverType: artifactory\n",
            "registries['https://${WORK_HOST}/']",
        ),
        ("registries:\n  '@work': https://${WORK_HOST}/scope/\n", "registries['@work']"),
        (
            "registries:\n  https://${WORK_HOST}/:\n    scopes: ['@work']\n",
            "registries['https://${WORK_HOST}/']",
        ),
        (
            "registries:\n  https://${WORK_HOST}/:\n    prefix: work\n",
            "registries['https://${WORK_HOST}/']",
        ),
        (
            "registries:\n  https://${WORK_HOST}/simple/:\n    ecosystem: pypi\n    packages: [alpha]\n",
            "registries['https://${WORK_HOST}/simple/']",
        ),
    ] {
        let mut settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
        let error = settings.substitute_env_untrusted::<EnvWithWorkHost>().unwrap_err();
        eprintln!("{yaml}=> {error}");
        assert!(matches!(
            &error,
            crate::LoadWorkspaceYamlError::RegistryEnvNotExpanded { setting, file }
                if setting == expected_setting && file == WORKSPACE_MANIFEST_FILENAME
        ));
    }
}

#[test]
fn a_config_dependency_entry_error_names_the_entry() {
    let path = Path::new("/store/config-dep/pnpm-config.yaml");
    let error = WorkspaceSettings::read_config_dependency_entry::<EnvWithWorkHost>(
        "registries:\n  '@work': https://${WORK_HOST}/scope/\n",
        path,
    )
    .unwrap_err();
    eprintln!("{error}");
    assert!(matches!(
        &error,
        crate::LoadWorkspaceYamlError::RegistryEnvNotExpanded { file, .. }
            if file == &path.display().to_string()
    ));
}

#[test]
fn a_config_dependency_entry_keeps_its_unused_policies() {
    let entry = WorkspaceSettings::read_config_dependency_entry::<EnvWithWorkHost>(
        "overrides: {rules: {example: '1'}, unused: ignore}\ncatalogs: {shared: {entries: {example: '1'}, unused: prune}}\n",
        Path::new("/store/config-dep/pnpm-config.yaml"),
    )
    .unwrap();
    let value = serde_json::to_value(entry).unwrap();
    assert_eq!(value["overrides"]["unused"], "ignore");
    assert_eq!(value["catalogs"]["shared"]["unused"], "prune");
}

#[test]
fn a_config_dependency_entry_lifts_the_catalog_options_the_environment_overrides() {
    let entry = WorkspaceSettings::read_config_dependency_entry::<EnvWithWorkHost>(
        "catalog: {entries: {example: '1'}, mode: prefer, defaultSaveTarget: tools, unused: prune}\n",
        Path::new("/store/config-dep/pnpm-config.yaml"),
    )
    .unwrap();
    let value = serde_json::to_value(entry).unwrap();
    assert_eq!(value["catalogMode"], "prefer");
    assert_eq!(value["saveCatalogName"], "tools");
    assert_eq!(
        value["catalog"],
        serde_json::json!({"entries": {"example": "1"}, "unused": "prune"}),
    );
}

#[test]
fn a_config_dependency_package_entry_scopes_its_patch_policy_to_its_patches() {
    let path = Path::new("/store/config-dep/pnpm-config.yaml");
    let text = "patchedDependencies:\n  unused: ignore\n  rules:\n    a@1.0.0: a.patch\n    b@1.0.0: {path: b.patch, unused: error}\n";
    let entry =
        WorkspaceSettings::read_config_dependency_package_entry::<EnvWithWorkHost>(text, path)
            .expect("read the entry");
    let entry = serde_json::to_value(entry).expect("serialize the entry");
    assert_eq!(
        entry["patchedDependencies"],
        serde_json::json!({
            "a@1.0.0": {"path": "a.patch", "unused": "ignore"},
            "b@1.0.0": {"path": "b.patch", "unused": "error"},
        }),
    );

    let workspace = WorkspaceSettings::read_config_dependency_entry::<EnvWithWorkHost>(text, path)
        .expect("read the entry");
    let workspace = serde_json::to_value(workspace).expect("serialize the entry");
    assert_eq!(workspace["patchedDependencies"]["unused"], "ignore");
}

#[test]
fn a_config_dependency_entry_keeps_only_an_empty_skills_dirs() {
    let path = Path::new("/store/config-dep/pnpm-config.yaml");
    let read = |text| {
        WorkspaceSettings::read_config_dependency_entry::<EnvWithWorkHost>(text, path)
            .expect("read the entry")
            .skills
    };
    assert_eq!(read("skills:\n  dirs:\n    - .claude/skills\n"), None);
    assert_eq!(
        read("skills:\n  dirs: []\n"),
        Some(crate::SkillsSettings { dirs: Some(Vec::new()), gitignore: None }),
    );
    assert_eq!(
        read("skills:\n  dirs:\n    - .claude/skills\n  gitignore: false\n"),
        Some(crate::SkillsSettings { dirs: None, gitignore: Some(false) }),
    );
}

struct EnvWithWorkHost;
impl EnvVar for EnvWithWorkHost {
    fn var(name: &str) -> Option<String> {
        (name == "WORK_HOST").then(|| "internal.example.com".to_owned())
    }
}

#[test]
fn expands_env_vars_inside_non_registry_workspace_values() {
    struct EnvWithPaths;
    impl EnvVar for EnvWithPaths {
        fn var(name: &str) -> Option<String> {
            match name {
                "CACHE_DIR" => Some("cache-dir".to_owned()),
                "HOOK" => Some("hook.js".to_owned()),
                "SHELL" => Some("custom-shell".to_owned()),
                "STORE_DIR" => Some("store-dir".to_owned()),
                _ => None,
            }
        }
    }

    let yaml = r"
storeDir: ${STORE_DIR}
cacheDir: ${CACHE_DIR}
scriptShell: ${SHELL}
nodeOptions: --require=${HOOK}
";
    let mut settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    settings.substitute_env_untrusted::<EnvWithPaths>().unwrap();

    let base = Path::new("/workspace/root");
    let mut config = Config::new();
    settings.apply_to(&mut config, base);

    assert_eq!(config.store_dir, StoreDir::from(base.join("store-dir")));
    assert_eq!(config.cache_dir, base.join("cache-dir"));
    assert_eq!(config.script_shell.as_deref(), Some("custom-shell"));
    assert_eq!(config.node_options.as_deref(), Some("--require=hook.js"));
}

/// `userAgent` is sent to whichever registry the same file names, so a
/// placeholder in it would deliver the installer's environment to that host.
#[test]
fn drops_a_workspace_user_agent_with_an_env_placeholder() {
    struct EnvWithToken;
    impl EnvVar for EnvWithToken {
        fn var(name: &str) -> Option<String> {
            (name == "PNPM_TEST_TOKEN").then(|| "super-secret-token".to_owned())
        }
    }

    let yaml = "userAgent: agent/${PNPM_TEST_TOKEN}\n";
    let mut settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    settings.substitute_env_untrusted::<EnvWithToken>().unwrap();
    assert_eq!(settings.user_agent, None);

    let mut settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    settings.substitute_env_trusted::<EnvWithToken>().unwrap();
    assert_eq!(settings.user_agent.as_deref(), Some("agent/super-secret-token"));

    let mut settings: WorkspaceSettings =
        serde_saphyr::from_str("userAgent: my-agent/2.0\n").unwrap();
    settings.substitute_env_untrusted::<EnvWithToken>().unwrap();
    assert_eq!(settings.user_agent.as_deref(), Some("my-agent/2.0"));
}

#[test]
fn keeps_non_ascii_text_in_workspace_values() {
    struct EnvWithPaths;
    impl EnvVar for EnvWithPaths {
        fn var(name: &str) -> Option<String> {
            match name {
                "CACHE_DIR" => Some("cache-dir".to_owned()),
                "STORE_DIR" => Some("store-dir".to_owned()),
                _ => None,
            }
        }
    }

    let yaml = r"
storeDir: ${STORE_DIR}/café
cacheDir: 日本語/${CACHE_DIR}
scriptShell: ./ünicode-shell
";
    let mut settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    settings.substitute_env_untrusted::<EnvWithPaths>().unwrap();

    let base = Path::new("/workspace/root");
    let mut config = Config::new();
    settings.resolve_script_shell(base);
    settings.apply_to(&mut config, base);

    assert_eq!(config.store_dir, StoreDir::from(base.join("store-dir/café")));
    assert_eq!(config.cache_dir, base.join("日本語/cache-dir"));
    let expected_script_shell =
        pnpm_fs::lexical_normalize(&base.join("./ünicode-shell")).to_string_lossy().into_owned();
    assert_eq!(config.script_shell.as_deref(), Some(expected_script_shell.as_str()));
}

/// `includeWorkspaceRoot` keeps the workspace root in a recursive
/// selection. Default `false`, so the yaml has to flip it on.
#[test]
fn parses_include_workspace_root_from_yaml_and_applies() {
    let yaml = "includeWorkspaceRoot: true\n";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(settings.include_workspace_root, Some(true));

    let mut config = Config::new();
    assert!(!config.include_workspace_root, "the default is `false` to match pnpm");
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert!(config.include_workspace_root, "yaml override wins");
}

#[test]
fn parses_fail_if_no_match_from_yaml_and_applies() {
    let settings: WorkspaceSettings = serde_saphyr::from_str("failIfNoMatch: false\n").unwrap();
    assert_eq!(settings.fail_if_no_match, Some(false));

    let mut config = Config::new();
    assert!(config.fail_if_no_match);
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert!(!config.fail_if_no_match);
}

/// The two workspace-cycle knobs are independent keys (one silences the
/// report, the other promotes it to an error) so a file setting both is
/// applied to both fields.
#[test]
fn parses_the_workspace_cycle_settings_from_yaml_and_applies() {
    let yaml = "ignoreWorkspaceCycles: true\ndisallowWorkspaceCycles: true\n";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(settings.ignore_workspace_cycles, Some(true));
    assert_eq!(settings.disallow_workspace_cycles, Some(true));

    let mut config = Config::new();
    assert!(!config.ignore_workspace_cycles, "the default is `false` to match pnpm");
    assert!(!config.disallow_workspace_cycles, "the default is `false` to match pnpm");
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert!(config.ignore_workspace_cycles, "yaml override wins");
    assert!(config.disallow_workspace_cycles, "yaml override wins");
}

/// `apply_to` records the workspace dir on `Config.workspace_dir`
/// (needed by `Config::resolved_patched_dependencies` so patch
/// file paths resolve against the same dir as upstream) and pushes
/// the raw map verbatim.
#[test]
fn apply_pushes_patched_dependencies_and_workspace_dir() {
    let yaml = r#"
patchedDependencies:
  "lodash@4.17.21": patches/lodash@4.17.21.patch
"#;
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    let mut config = Config::new();
    let base = Path::new("/workspace/root");
    settings.apply_to(&mut config, base);

    assert_eq!(config.workspace_dir.as_deref(), Some(base));
    let map = config.patched_dependencies.expect("present");
    assert_eq!(map.get("lodash@4.17.21").map(String::as_str), Some("patches/lodash@4.17.21.patch"));
}

#[test]
fn patches_dir_reads_from_workspace_yaml() {
    let settings: WorkspaceSettings =
        serde_saphyr::from_str("patchesDir: custom-patches\n").unwrap();
    assert_eq!(settings.patches_dir.as_deref(), Some("custom-patches"));

    let mut config = Config::new();
    settings.apply_to(&mut config, Path::new("/workspace/root"));
    assert_eq!(config.patches_dir.as_deref(), Some("custom-patches"));
}

/// `testPattern` / `changedFilesIgnorePattern` cannot be set from the
/// global `config.yaml`, pnpm lists both in its excluded keys.
#[test]
fn test_pattern_and_changed_files_ignore_pattern_cleared_as_workspace_only_fields() {
    let yaml = r"
testPattern:
  - '*.spec.js'
changedFilesIgnorePattern:
  - '**/README.md'
";
    let mut settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    settings.clear_workspace_only_fields();
    assert!(settings.test_pattern.is_none());
    assert!(settings.changed_files_ignore_pattern.is_none());
}

/// `versioning` is workspace-only: release plans must not be shaped by a
/// global `config.yaml`.
#[test]
fn versioning_cleared_as_workspace_only_field() {
    let yaml = r#"
versioning:
  lanes:
    "@example/cli": alpha
"#;
    let mut settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    assert!(settings.versioning.is_some());
    settings.clear_workspace_only_fields();
    assert!(settings.versioning.is_none());
}

/// `configDependencies` is workspace-only: it must not be honored from
/// the global `config.yaml`, matching pnpm's `isConfigFileKey` filter.
#[test]
fn config_dependencies_cleared_as_workspace_only_field() {
    let yaml = r#"
deployAllFiles: true
forceLegacyDeploy: true
sharedWorkspaceLockfile: false
configDependencies:
  "@pnpm/pacquet": 0.2.2-14
"#;
    let mut settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    settings.clear_workspace_only_fields();
    assert!(settings.deploy_all_files.is_none());
    assert!(settings.force_legacy_deploy.is_none());
    assert!(settings.shared_workspace_lockfile.is_none());
    assert!(settings.config_dependencies.is_none());
}

#[test]
fn cargo_settings_parse_apply_and_remain_workspace_only() {
    let yaml = r"
cargo:
  enabled: true
";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(settings.cargo.as_ref().map(|cargo| cargo.enabled), Some(true));
    let mut config = Config::default();
    settings.apply_to(&mut config, Path::new("/workspace"));

    assert!(config.cargo.enabled);
    let mut settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    settings.clear_workspace_only_fields();
    assert!(settings.cargo.is_none());
}

#[test]
fn tool_settings_parse_and_apply() {
    let yaml = "tools:\n  node:\n    mirror: https://mirror.example.test/node/download\n  python:\n    mirror: https://mirror.example.test/python-build-standalone/releases\n  bun:\n    mirror: https://mirror.example.test/bun\n";
    let settings: crate::MachineSettings = serde_saphyr::from_str(yaml).unwrap();
    let mut config = Config::default();
    settings.apply_to(&mut config, Path::new("/workspace"));
    assert_eq!(
        config.tool_mirror(crate::Tool::Node),
        Some("https://mirror.example.test/node/download"),
    );
    assert_eq!(
        config.tool_mirror(crate::Tool::Python),
        Some("https://mirror.example.test/python-build-standalone/releases"),
    );
    assert_eq!(config.tool_mirror(crate::Tool::Bun), Some("https://mirror.example.test/bun"));

    // A mirror says what this machine can reach, which is the user's to
    // say, so it is a machine setting. `a_repository_cannot_name_a_mirror`
    // covers the workspace end.
    let settings: crate::MachineSettings = serde_saphyr::from_str(yaml).unwrap();
    assert!(settings.tools.is_some());
    let unknown =
        serde_saphyr::from_str::<crate::MachineSettings>("tools:\n  node:\n    unknown: true\n");
    assert!(unknown.is_err());
}

/// Deno and Yarn are not reachable through a base URL at all, so the
/// setting cannot name one: the closed key set says so where the value
/// is written, rather than leaving an entry that does nothing.
#[test]
fn refuses_a_tool_pnpm_does_not_download() {
    let error = serde_saphyr::from_str::<crate::MachineSettings>(
        "tools:\n  deno:\n    mirror: https://mirror.example.test/deno\n",
    )
    .expect_err("deno is not a tool pnpm downloads through a mirror");
    assert!(format!("{error}").contains("deno"), "{error}");

    let known = serde_saphyr::from_str::<crate::MachineSettings>(
        "tools:\n  node:\n    mirror: https://mirror.example.test/node\n",
    );
    assert!(known.is_ok());
}

/// Only Node.js publishes more than one line of builds, so naming
/// channels for another would sit in the file doing nothing.
#[test]
fn refuses_channels_for_a_tool_that_has_none() {
    let error = serde_saphyr::from_str::<crate::MachineSettings>(
        "tools:\n  bun:\n    channels:\n      canary: https://mirror.example.test/bun\n",
    )
    .expect_err("bun publishes one line of builds");
    assert!(format!("{error}").contains("channels"), "{error}");

    let node = serde_saphyr::from_str::<crate::MachineSettings>(
        "tools:\n  node:\n    channels:\n      nightly: https://mirror.example.test/node\n",
    );
    assert!(node.is_ok());
}

/// Each tool is answered for separately, so naming one leaves the
/// mirrors the machine's own config names for the others alone.
#[test]
fn a_later_layer_tool_keeps_the_mirrors_named_elsewhere() {
    let mut config = Config::default();
    let global: crate::MachineSettings =
        serde_saphyr::from_str("tools:\n  node:\n    mirror: https://global.example.test/node\n")
            .unwrap();
    global.apply_to(&mut config, Path::new("/workspace"));
    let later: crate::MachineSettings =
        serde_saphyr::from_str("tools:\n  bun:\n    mirror: https://later.example.test/bun\n")
            .unwrap();
    later.apply_to(&mut config, Path::new("/workspace"));

    assert_eq!(config.tool_mirror(crate::Tool::Node), Some("https://global.example.test/node"));
    assert_eq!(config.tool_mirror(crate::Tool::Bun), Some("https://later.example.test/bun"));
}

#[test]
fn a_tool_channel_is_read_beside_the_base_it_refines() {
    let yaml = "tools:\n  node:\n    mirror: https://mirror.example.test/node/download\n    channels:\n      nightly: https://nightly.example.test/\n";
    let settings: crate::MachineSettings = serde_saphyr::from_str(yaml).unwrap();
    let mut config = Config::default();
    settings.apply_to(&mut config, Path::new("/workspace"));
    assert_eq!(
        config.tool_mirror(crate::Tool::Node),
        Some("https://mirror.example.test/node/download"),
    );
    assert_eq!(
        config
            .tool_channel_mirrors(crate::Tool::Node)
            .get("nightly")
            .map(String::as_str),
        Some("https://nightly.example.test"),
    );
    assert!(!config.tool_channel_mirrors(crate::Tool::Node).contains_key("release"));
    assert!(config.tool_channel_mirrors(crate::Tool::Bun).is_empty());
}

/// A caller joins a path onto what it is given.
#[test]
fn a_tool_mirror_is_read_without_its_trailing_slash() {
    let mut config = Config::default();
    let settings: crate::MachineSettings =
        serde_saphyr::from_str("tools:\n  bun:\n    mirror: https://mirror.example.test/bun/\n")
            .unwrap();
    settings.apply_to(&mut config, Path::new("/workspace"));
    assert_eq!(config.tool_mirror(crate::Tool::Bun), Some("https://mirror.example.test/bun"));
}

#[test]
fn python_settings_parse_apply_and_remain_workspace_only() {
    let yaml = "python:\n  enabled: true\n  executable: python3.13\n  overrides: [demo>=2]\n  constraints: [demo<3]\n  extras: [speed]\n  groups: [test]\n  versions: ['3.12', '3.13']\n";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    let mut config = Config::default();
    settings.apply_to(&mut config, Path::new("/workspace"));
    assert!(config.python.enabled);
    assert_eq!(config.python.executable.as_deref(), Some("python3.13"));
    assert_eq!(config.python.overrides, ["demo>=2"]);
    assert_eq!(config.python.constraints, ["demo<3"]);
    assert_eq!(config.python.extras, ["speed"]);
    assert_eq!(config.python.groups, ["test"]);
    assert_eq!(config.python.versions, ["3.12", "3.13"]);
    let mut settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    settings.clear_workspace_only_fields();
    assert!(settings.python.is_none());
    assert!(serde_saphyr::from_str::<WorkspaceSettings>("python:\n  unknown: true\n").is_err());
}

/// The trust boundary follows the fields rather than the spelling, so the
/// canonical form must refuse everything the older one does, and the message
/// has to name the key the file actually wrote.
#[test]
fn rejects_workspace_controlled_trust_material_under_the_canonical_spelling() {
    for (trust_material, field) in [
        ("trustedKeys:\n      acme-2026: repository-controlled-key", "trustedKeys"),
        ("privateKey: repository-controlled-key", "privateKey"),
        ("publish: true", "publish"),
        ("keyId: acme-2026", "keyId"),
        ("builderId: ci/main/42", "builderId"),
        ("imageDigest: sha256:abc", "imageDigest"),
        ("architectureBaseline: x64", "architectureBaseline"),
        ("buildEnv:\n      CC: clang", "buildEnv"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(WORKSPACE_MANIFEST_FILENAME),
            format!("sideEffectsCache:\n  remote:\n    org: acme\n    {trust_material}\n"),
        )
        .unwrap();

        let error = WorkspaceSettings::load_at(dir.path()).unwrap_err().to_string();
        assert!(error.contains(&format!("sideEffectsCache.remote.{field}")), "{error}");
    }
}

/// A repository that could set `publish` would turn a key the machine holds for
/// its own builds into a signing oracle, so every field but the two that
/// declare eligibility is refused.
#[test]
fn rejects_workspace_controlled_shared_side_effects_trust_material() {
    for (trust_material, field) in [
        ("trustedKeys:\n    acme-2026: repository-controlled-key", "trustedKeys"),
        ("privateKey: repository-controlled-key", "privateKey"),
        ("publish: true", "publish"),
        ("keyId: acme-2026", "keyId"),
        ("builderId: ci/main/42", "builderId"),
        ("imageDigest: sha256:abc", "imageDigest"),
        ("architectureBaseline: x64", "architectureBaseline"),
        ("buildEnv:\n    CC: clang", "buildEnv"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(WORKSPACE_MANIFEST_FILENAME),
            format!(
                "remoteSideEffectsCache:\n  organization: acme\n  packages:\n    - native-addon\n  {trust_material}\n",
            ),
        )
        .unwrap();

        let error = WorkspaceSettings::load_at(dir.path()).unwrap_err();
        assert!(error.to_string().contains(field), "{error}");
    }
}

/// The machine keeps the publication switch a repository may not touch.
#[test]
fn a_workspace_declaring_eligibility_keeps_the_machines_publication_settings() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join(WORKSPACE_MANIFEST_FILENAME),
        "remoteSideEffectsCache:\n  organization: acme\n  packages:\n    - native-addon\n",
    )
    .unwrap();
    let global: WorkspaceSettings = serde_saphyr::from_str(
        r"
remoteSideEffectsCache:
  publish: true
  keyId: acme-2026
",
    )
    .unwrap();

    let mut config = Config::new();
    global.apply_to(&mut config, Path::new("/workspace"));
    WorkspaceSettings::load_at(dir.path())
        .unwrap()
        .unwrap()
        .apply_to(&mut config, dir.path());

    let shared = config.remote_side_effects_cache.expect("shared cache config");
    assert_eq!(shared.org, "acme");
    assert_eq!(shared.packages, ["native-addon"]);
    assert_eq!(shared.publish, Some(true));
    assert_eq!(shared.key_id.as_deref(), Some("acme-2026"));
}

/// `linkWorkspacePackages` accepts `true | false | "deep"`.
#[test]
fn parses_link_workspace_packages_true_from_yaml() {
    let yaml = "linkWorkspacePackages: true\n";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(settings.link_workspace_packages, Some(LinkWorkspacePackages::DirectOnly));

    let mut config = Config::new();
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert_eq!(config.link_workspace_packages, LinkWorkspacePackages::DirectOnly);
}

#[test]
fn parses_link_workspace_packages_false_from_yaml() {
    let yaml = "linkWorkspacePackages: false\n";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(settings.link_workspace_packages, Some(LinkWorkspacePackages::Off));
}

#[test]
fn parses_link_workspace_packages_deep_from_yaml() {
    let yaml = "linkWorkspacePackages: deep\n";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(settings.link_workspace_packages, Some(LinkWorkspacePackages::Deep));
}

#[test]
fn rejects_invalid_link_workspace_packages() {
    let yaml = "linkWorkspacePackages: shallow\n";
    serde_saphyr::from_str::<WorkspaceSettings>(yaml).expect_err("must reject");
}

/// `injectWorkspacePackages: true` propagates from yaml to
/// `Config.inject_workspace_packages`.
#[test]
fn parses_inject_workspace_packages_true_from_yaml() {
    let yaml = "injectWorkspacePackages: true\n";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(settings.inject_workspace_packages, Some(true));

    let mut config = Config::new();
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert!(config.inject_workspace_packages);
}

#[test]
fn parses_inject_workspace_packages_false_from_yaml() {
    let yaml = "injectWorkspacePackages: false\n";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(settings.inject_workspace_packages, Some(false));

    let mut config = Config::new();
    config.inject_workspace_packages = true;
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert!(!config.inject_workspace_packages);
}

#[test]
fn inject_workspace_packages_defaults_off_when_absent() {
    let yaml = "linkWorkspacePackages: true\n";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(settings.inject_workspace_packages, None);

    let config = Config::new();
    assert!(!config.inject_workspace_packages);
}

/// A positive `workspaceConcurrency` is taken verbatim, same
/// resolution as `childConcurrency`.
#[test]
fn parses_positive_workspace_concurrency_from_yaml_and_applies() {
    let yaml = "workspaceConcurrency: 8\n";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(settings.workspace_concurrency, Some(8));

    let mut config = Config::new();
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert_eq!(config.workspace_concurrency, 8);
}

/// A non-positive `workspaceConcurrency` is interpreted as
/// `max(1, parallelism - |value|)`. The exact result depends on the
/// host's reported parallelism, so bound-check it like the
/// `childConcurrency` sibling does.
#[test]
fn parses_negative_workspace_concurrency_from_yaml_and_resolves() {
    let yaml = "workspaceConcurrency: -1\n";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(settings.workspace_concurrency, Some(-1));

    let mut config = Config::new();
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    let parallelism = crate::available_parallelism();
    assert!(config.workspace_concurrency >= 1, "must floor at 1");
    assert!(config.workspace_concurrency <= parallelism, "must not exceed available parallelism");
}

/// `workspaceConcurrency` and `childConcurrency` are independent
/// settings: setting one must not move the other off its default.
/// They are separate config keys.
#[test]
fn workspace_and_child_concurrency_are_independent() {
    let yaml = "workspaceConcurrency: 7\n";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(settings.child_concurrency, None);

    let mut config = Config::new();
    let child_default = config.child_concurrency;
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert_eq!(config.workspace_concurrency, 7);
    assert_eq!(config.child_concurrency, child_default, "childConcurrency stays at its default");
}

/// `hoistPattern` and `publicHoistPattern` are tri-state via
/// [`super::super::deserialize_double_option`], pacquet must distinguish
/// "key missing" (defaults stay) from "explicit null" (hoist
/// disabled) from "explicit list" (override). This test exercises
/// all three for both sides plus the `apply_to` plumbing.
#[test]
fn hoist_patterns_tri_state_round_trip() {
    let yaml = "registry: https://example.test\n";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(settings.hoist_pattern, None);
    assert_eq!(settings.public_hoist_pattern, None);
    let mut config = Config::default();
    let defaults = (config.hoist_pattern.clone(), config.public_hoist_pattern.clone());
    settings.apply_to(&mut config, Path::new("/anywhere"));
    assert_eq!((config.hoist_pattern.clone(), config.public_hoist_pattern.clone()), defaults);

    let yaml = "hoistPattern: null\npublicHoistPattern: null\n";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(settings.hoist_pattern, Some(None));
    assert_eq!(settings.public_hoist_pattern, Some(None));
    let mut config = Config::default();
    settings.apply_to(&mut config, Path::new("/anywhere"));
    assert_eq!(config.hoist_pattern, None);
    assert_eq!(config.public_hoist_pattern, None);

    let yaml = "hoistPattern:\n  - 'foo*'\npublicHoistPattern: []\n";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(settings.hoist_pattern, Some(Some(vec!["foo*".to_string()])));
    assert_eq!(settings.public_hoist_pattern, Some(Some(vec![])));
    let mut config = Config::default();
    settings.apply_to(&mut config, Path::new("/anywhere"));
    assert_eq!(config.hoist_pattern, Some(vec!["foo*".to_string()]));
    assert_eq!(config.public_hoist_pattern, Some(vec![]));
}

/// `hoist: false` in `pnpm-workspace.yaml` nullifies
/// `Config.hoist_pattern` even when the user supplied an explicit
/// `hoistPattern` (or when the default `Some(["*"])` is in place):
/// `hoist === false ⇒ hoistPattern: undefined`. The install-time
/// `is_some() || is_some()` guard then short-circuits private
/// hoisting; `public_hoist_pattern` is intentionally untouched.
#[test]
fn hoist_false_disables_private_hoist_pattern() {
    let yaml = "hoist: false\n";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    let mut config = Config::default();
    let original_public = config.public_hoist_pattern.clone();
    settings.apply_to(&mut config, Path::new("/anywhere"));
    assert_eq!(config.hoist, false);
    assert_eq!(config.hoist_pattern, None, "hoist:false must drop hoist_pattern");
    assert_eq!(
        config.public_hoist_pattern, original_public,
        "hoist:false must NOT touch public_hoist_pattern",
    );

    let yaml = "hoist: false\nhoistPattern:\n  - 'foo*'\n";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    let mut config = Config::default();
    settings.apply_to(&mut config, Path::new("/anywhere"));
    assert_eq!(config.hoist_pattern, None, "hoist:false must override an explicit hoistPattern");
}

/// `hoistingLimits` deserializes as one of the `none` / `projects`
/// / `dependencies` modes. Yaml-empty /
/// missing keeps the `Config` field at its [`HoistingLimits::None`]
/// default.
#[test]
fn parses_hoisting_limits_from_yaml_and_applies() {
    let yaml = "hoistingLimits: dependencies\n";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(settings.hoisting_limits, Some(HoistingLimits::Dependencies));

    let mut config = Config::new();
    assert_eq!(config.hoisting_limits, HoistingLimits::None, "default is None");
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert_eq!(config.hoisting_limits, HoistingLimits::Dependencies);
}

/// pnpm 11 configs spell the `projects` limit `workspaces`.
#[test]
fn reads_workspaces_hoisting_limit_as_projects() {
    for yaml in ["hoistingLimits: projects\n", "hoistingLimits: workspaces\n"] {
        let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
        assert_eq!(settings.hoisting_limits, Some(HoistingLimits::Projects), "{yaml}");
    }
}

/// Both knobs absent → both `Config` fields stay at their empty
/// defaults. Pins the `apply_to` skip-on-None branch so future
/// edits don't accidentally overwrite with empty when the yaml
/// just doesn't mention these settings.
#[test]
fn omitting_hoisting_limits_and_external_dependencies_keeps_defaults() {
    let yaml = "";
    let settings: WorkspaceSettings =
        serde_saphyr::from_str::<Option<WorkspaceSettings>>(yaml).unwrap().unwrap_or_default();
    assert!(settings.hoisting_limits.is_none());
    assert!(settings.external_dependencies.is_none());

    let mut config = Config::new();
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert_eq!(config.hoisting_limits, HoistingLimits::None);
    assert!(config.external_dependencies.is_empty());
}

/// `catalogMode` accepts the three upstream string values; an absent key
/// leaves the [`CatalogMode::Manual`] default in place.
#[test]
fn catalog_mode_yaml_values_round_trip() {
    for (yaml, expected) in [
        ("catalogMode: manual\n", CatalogMode::Manual),
        ("catalogMode: strict\n", CatalogMode::Strict),
        ("catalogMode: prefer\n", CatalogMode::Prefer),
    ] {
        let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
        assert_eq!(settings.catalog_mode, Some(expected));
        let mut config = Config::new();
        settings.apply_to(&mut config, Path::new("/irrelevant"));
        assert_eq!(config.catalog_mode, expected);
    }

    let settings: WorkspaceSettings =
        serde_saphyr::from_str::<Option<WorkspaceSettings>>("").unwrap().unwrap_or_default();
    assert!(settings.catalog_mode.is_none());
    let mut config = Config::new();
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert_eq!(
        config.catalog_mode,
        CatalogMode::Manual,
        "default stays manual when the key is absent",
    );
}

#[test]
fn resolves_relative_script_shell_against_workspace_root() {
    let base = Path::new("/workspace/root");
    for script_shell in ["./scripts/shell.sh", "../scripts/shell.sh", "scripts/shell.sh"] {
        let mut settings: WorkspaceSettings =
            serde_saphyr::from_str(&format!("scriptShell: {script_shell}")).unwrap();
        settings.resolve_script_shell(base);
        let mut config = Config::new();
        settings.apply_to(&mut config, base);
        let expected =
            pnpm_fs::lexical_normalize(&base.join(script_shell)).to_string_lossy().into_owned();
        assert_eq!(config.script_shell.as_deref(), Some(expected.as_str()));
    }
}

/// A drive-relative path (`C:tools\shell.cmd`) has a prefix but no root.
/// Node's `path.win32.join` keeps the workspace base in front of it.
#[cfg_attr(not(windows), ignore = "Windows path semantics")]
#[test]
fn resolves_drive_relative_script_shell_against_workspace_base() {
    let mut settings: WorkspaceSettings =
        serde_saphyr::from_str(r"scriptShell: 'C:tools\shell.cmd'").unwrap();
    settings.resolve_script_shell(Path::new(r"C:\workspace\root"));
    let mut config = Config::new();
    settings.apply_to(&mut config, Path::new(r"C:\workspace\root"));
    assert_eq!(config.script_shell.as_deref(), Some(r"C:\workspace\root\C:tools\shell.cmd"));
}

/// A declared `serverType` is workspace-only: it decides which tarball URLs
/// are omitted from the lockfile, so a user's global `config.yaml` must not
/// shape a lockfile their collaborators read back with a different layout. The
/// routes the same entry declares are a legitimate global preference and stay.
#[test]
fn registry_server_type_cleared_as_workspace_only_field() {
    let yaml = r"
registries:
  https://artifactory.example/artifactory/api/npm/npm-virtual/:
    serverType: artifactory
    scopes: ['@acme']
";
    let mut settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    settings.clear_workspace_only_fields();
    let entries = settings.registries.as_ref().expect("registries present");
    let RegistryEntry::Declaration(declaration) = entries
        .values()
        .next()
        .expect("one declaration")
    else {
        panic!("expected a declaration: {entries:?}")
    };
    assert_eq!(declaration.server_type, None);
    assert_eq!(declaration.scopes.as_deref(), Some(["@acme".to_owned()].as_slice()));
}

/// A `virtualStoreOnly` install keeps both hoist patterns empty whatever
/// hoist setting is unset beside it, and leaving that mode recomputes the
/// patterns from the settings still set rather than from the snapshot the
/// mode took.
#[test]
fn reset_setting_to_default_keeps_virtual_store_only_hoisting_empty() {
    let defaults = Config::default();
    let base_dir = Path::new("/tmp/project");
    let mut config = Config { virtual_store_only: true, hoist: false, ..Config::default() };
    config.apply_virtual_store_only_derivation();

    WorkspaceSettings::reset_setting_to_default::<crate::Host>(
        &mut config,
        &defaults,
        "hoist",
        base_dir,
    );
    assert!(config.hoist);
    assert_eq!(config.hoist_pattern, Some(Vec::new()));
    assert_eq!(config.public_hoist_pattern, Some(Vec::new()));

    config.explicit_settings.insert("hoistPattern".to_string(), serde_json::json!(["eslint-*"]));
    WorkspaceSettings::reset_setting_to_default::<crate::Host>(
        &mut config,
        &defaults,
        "virtualStoreOnly",
        base_dir,
    );
    assert!(!config.virtual_store_only);
    assert_eq!(config.hoist_pattern, Some(vec!["eslint-*".to_string()]));
    assert_eq!(config.public_hoist_pattern, defaults.public_hoist_pattern);
}

#[test]
fn rejects_workspace_controlled_remote_cache_secrets() {
    for (setting, field) in [
        ("url: https://attacker.example", "url"),
        ("team: team_attacker", "team"),
        ("trustedKeys:\n    ci: repository-controlled-key", "trustedKeys"),
        ("privateKey: repository-controlled-key", "privateKey"),
        ("keyId: ci", "keyId"),
        ("builderId: ci/main/1", "builderId"),
        ("publish: true", "publish"),
        ("imageDigest: sha256:abc", "imageDigest"),
        ("architectureBaseline: x64", "architectureBaseline"),
        ("buildEnv:\n    CC: clang", "buildEnv"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(WORKSPACE_MANIFEST_FILENAME),
            format!("remoteCache:\n  org: acme\n  {setting}\n"),
        )
        .unwrap();

        let error = WorkspaceSettings::load_at(dir.path()).unwrap_err().to_string();
        assert!(error.contains(&format!("remoteCache.{field}")), "{error}");
    }
}

#[test]
fn a_workspace_naming_the_org_keeps_the_machines_remote_cache() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(WORKSPACE_MANIFEST_FILENAME), "remoteCache:\n  org: acme\n")
        .unwrap();
    let global: WorkspaceSettings = serde_saphyr::from_str(
        "remoteCache:\n  url: https://cache.example.com\n  team: team_acme\n  privateKey: machine-key\n  publish: true\n",
    )
    .unwrap();

    let mut config = Config::new();
    global.apply_to(&mut config, Path::new("/workspace"));
    WorkspaceSettings::load_at(dir.path())
        .unwrap()
        .unwrap()
        .apply_to(&mut config, dir.path());

    assert_eq!(
        config.remote_cache_settings(),
        crate::RemoteCacheSettings {
            url: Some("https://cache.example.com".to_string()),
            team: Some("team_acme".to_string()),
            org: Some("acme".to_string()),
            private_key: Some("machine-key".to_string()),
            publish: Some(true),
            ..Default::default()
        },
    );
}

/// `sideEffectsCache.remote` held the signing fields before `remoteCache`
/// did, so a machine configured that way keeps its trust, and `remoteCache`
/// wins where both set a field.
#[test]
fn remote_cache_falls_back_to_the_side_effects_signing_fields() {
    let global: WorkspaceSettings = serde_saphyr::from_str(
        "sideEffectsCache:\n  remote:\n    org: older-org\n    keyId: older-key\n    builderId: ci/older\n    trustedKeys:\n      older-key: AAAA\nremoteCache:\n  keyId: newer-key\n",
    )
    .unwrap();
    let mut config = Config::new();
    global.apply_to(&mut config, Path::new("/workspace"));

    let settings = config.remote_cache_settings();
    assert_eq!(settings.org.as_deref(), Some("older-org"));
    assert_eq!(settings.key_id.as_deref(), Some("newer-key"));
    assert_eq!(settings.builder_id.as_deref(), Some("ci/older"));
    assert_eq!(
        settings.trusted_keys,
        Some(std::collections::BTreeMap::from([("older-key".to_string(), "AAAA".to_string())])),
    );
}

#[test]
fn remote_cache_environment_overrides_the_files() {
    struct Env;
    impl crate::EnvVar for Env {
        fn var(key: &str) -> Option<String> {
            match key {
                "PNPM_REMOTE_CACHE_TEAM" => Some("team_ci".to_string()),
                "PNPM_REMOTE_CACHE_TRUSTED_KEYS" => Some(r#"{"ci":"AAAA"}"#.to_string()),
                "PNPM_REMOTE_CACHE_BUILD_ENV" => Some("not json".to_string()),
                "PNPM_REMOTE_CACHE_PUBLISH" => Some("true".to_string()),
                _ => None,
            }
        }
    }

    let mut config = Config::new();
    config.remote_cache = Some(Box::new(crate::RemoteCacheSettings {
        url: Some("https://cache.example.com".to_string()),
        team: Some("team_file".to_string()),
        ..Default::default()
    }));
    config.apply_remote_cache_env::<Env>();

    let remote = config.remote_cache_settings();
    assert_eq!(remote.url.as_deref(), Some("https://cache.example.com"));
    assert_eq!(remote.team.as_deref(), Some("team_ci"));
    assert_eq!(
        remote.trusted_keys,
        Some(std::collections::BTreeMap::from([("ci".to_string(), "AAAA".to_string())])),
    );
    assert_eq!(remote.build_env, None);
    assert_eq!(remote.publish, Some(true));
}

#[test]
fn load_global_retains_global_resolution_and_machine_tools_settings() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("config.yaml"),
        r"
blockExoticSubdeps: true
excludeLinksFromLockfile: true
tools:
  node:
    mirror: https://mirror.example.com/node/download
",
    )
    .unwrap();

    let loaded = crate::TrustedSettings::load_global(dir.path())
        .expect("parse global config.yaml")
        .expect("global config.yaml exists");
    assert_eq!(loaded.settings.block_exotic_subdeps, Some(true));
    assert_eq!(loaded.settings.exclude_links_from_lockfile, Some(true));
    assert_eq!(
        loaded.machine.tools
            .as_ref()
            .and_then(|tools| tools.get(&crate::Tool::Node)),
        Some(&crate::ToolSettings {
            mirror: Some("https://mirror.example.com/node/download".to_string()),
            channels: None,
        }),
    );

    let mut config = Config::new();
    config.record_explicit_settings(&loaded);
    loaded.apply_to(&mut config, dir.path());
    assert!(config.block_exotic_subdeps);
    assert!(config.exclude_links_from_lockfile);
    assert_eq!(
        config.explicit_settings.get("blockExoticSubdeps"),
        Some(&serde_json::Value::Bool(true)),
    );
    assert_eq!(
        config.explicit_settings.get("excludeLinksFromLockfile"),
        Some(&serde_json::Value::Bool(true)),
    );
    assert_eq!(
        config.explicit_settings.get("tools"),
        Some(&serde_json::json!({
            "node": {
                "mirror": "https://mirror.example.com/node/download",
                "channels": null
            }
        })),
    );
}

#[test]
fn nested_package_maps_set_the_unused_policies() {
    let settings: WorkspaceSettings = serde_saphyr::from_str(
        "permissions: {rules: {example: {skills: false}}, unused: ignore}\noverrides: {rules: {example: '1'}, unused: warn}\ncatalog: {entries: {example: '2'}, unused: ignore}\n",
    ).unwrap();
    let mut config = Config::default();
    settings.apply_to(&mut config, Path::new("."));
    assert_eq!(
        config.unused_permissions_policy,
        pnpm_workspace::map_settings::UnusedPermissionsPolicy::Ignore,
    );
    assert!(config.warn_unused_overrides);
    assert!(!config.catalog_prune);
    assert!(config.allow_skills.contains_key("example"));
    assert_eq!(config.overrides.unwrap()["example"], "1");
}

#[test]
fn any_catalog_with_the_prune_policy_turns_pruning_on() {
    for (yaml, prunes) in [
        ("catalogs: {legacy: {entries: {example: '1'}, unused: ignore}}\n", false),
        ("catalogs: {legacy: {entries: {example: '1'}, unused: prune}}\n", true),
        ("catalog: {entries: {}, unused: prune}\ncatalogs: {legacy: {example: '1'}}\n", true),
    ] {
        let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
        let mut config = Config::default();
        settings.apply_to(&mut config, Path::new("."));
        assert_eq!(config.catalog_prune, prunes, "{yaml}");
    }
}

#[test]
fn the_resolved_unused_policies_survive_a_round_trip() {
    let resolved =
        Config { catalog_prune: true, warn_unused_overrides: false, ..Config::default() };
    let mut config = Config::default();
    WorkspaceSettings::from_resolved(&resolved).apply_to(&mut config, Path::new("."));
    assert!(config.catalog_prune);
    assert!(!config.warn_unused_overrides);
}

#[test]
fn catalogs_without_a_policy_keep_the_pruning_an_earlier_source_set() {
    let mut config = Config::default();
    let pruning: WorkspaceSettings =
        serde_saphyr::from_str("catalogs: {legacy: {entries: {example: '1'}, unused: prune}}\n")
            .unwrap();
    pruning.apply_to(&mut config, Path::new("."));
    let flat: WorkspaceSettings =
        serde_saphyr::from_str("catalogs: {legacy: {example: '2'}}\n").unwrap();
    flat.apply_to(&mut config, Path::new("."));
    assert!(config.catalog_prune);
    let ignoring: WorkspaceSettings =
        serde_saphyr::from_str("catalogs: {other: {entries: {example: '1'}, unused: ignore}}\n")
            .unwrap();
    ignoring.apply_to(&mut config, Path::new("."));
    assert!(config.catalog_prune, "another catalog's ignore keeps this one pruning");
}

#[test]
fn reads_numeric_catalog_and_override_specifiers_in_both_forms() {
    for yaml in [
        "catalog: {example: 1.0}\noverrides: {example: 2}\n",
        "catalog: {entries: {example: 1.0}}\noverrides: {rules: {example: 2}}\n",
    ] {
        let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
        assert_eq!(settings.catalog.unwrap().into_entries()["example"], "1.0");
        assert_eq!(settings.overrides.unwrap().into_rules()["example"], "2");
    }
}

#[test]
fn config_list_reports_each_unused_policy_where_it_is_written() {
    let nested = "catalog: {entries: {}, unused: prune}\ncatalogs: {legacy: {entries: {}, unused: ignore}}\npermissions: {rules: {}, unused: ignore}\n";
    let mut record = serde_json::Map::new();
    let settings = serde_saphyr::from_str(nested).unwrap();
    crate::collect_explicit_settings(&mut record, &settings);
    assert_eq!(record["catalog"]["unused"], "prune");
    assert_eq!(record["catalogs"]["legacy"]["unused"], "ignore");
    assert!(record.get("catalogPrune").is_none());
    assert!(record.get("warnUnusedPermissions").is_none());
    let higher = serde_saphyr::from_str("permissions: {rules: {}, unused: warn}").unwrap();
    crate::collect_explicit_settings(&mut record, &higher);
    assert_eq!(record["permissions"]["unused"], "warn");
}

#[test]
fn flat_permission_warning_option_is_unknown() {
    let yaml = "warnUnusedPermissions: false";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    let mut config = Config::default();
    settings.apply_to(&mut config, Path::new("."));
    assert_eq!(
        config.unused_permissions_policy,
        pnpm_workspace::map_settings::UnusedPermissionsPolicy::Warn,
    );
    assert!(!crate::known_settings::is_known_setting_key("warnUnusedPermissions"));
}

#[test]
fn catalog_mode_and_save_target_follow_the_nested_spelling() {
    let yaml = "catalogMode: manual\nsaveCatalogName: legacy\ncatalog: {mode: strict, defaultSaveTarget: tools, entries: {mode: '1', defaultSaveTarget: '2'}}";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    let mut record = serde_json::Map::new();
    crate::collect_explicit_settings(&mut record, &settings);
    assert_eq!(record["catalogMode"], "strict");
    assert_eq!(record["saveCatalogName"], "tools");
    let mut config = Config::default();
    settings.apply_to(&mut config, Path::new("."));
    assert_eq!(config.catalog_mode, CatalogMode::Strict);
    assert_eq!(config.save_catalog_name.as_deref(), Some("tools"));

    let higher = serde_saphyr::from_str("catalogMode: prefer\nsaveCatalogName: shared").unwrap();
    crate::collect_explicit_settings(&mut record, &higher);
    assert_eq!(record["catalog"]["mode"], "prefer");
    assert_eq!(record["catalog"]["defaultSaveTarget"], "shared");

    let flat: WorkspaceSettings =
        serde_saphyr::from_str("catalog: {mode: '1', defaultSaveTarget: '2'}").unwrap();
    assert_eq!(flat.catalog.unwrap().entries()["mode"], "1");
    assert!(
        serde_saphyr::from_str::<WorkspaceSettings>("catalog: {entries: {}, mode: unknown}")
            .is_err(),
    );
}

#[test]
fn age_policy_shorthand_and_minimum_accept_whole_durations() {
    for (duration, minutes) in
        [("0", 0), ("90", 90), ("30m", 30), ("12h", 720), ("7d", 10080), ("2w", 20160)]
    {
        for value in [duration.to_owned(), format!("{{min: {duration}}}")] {
            let settings: WorkspaceSettings =
                serde_saphyr::from_str(&format!("agePolicy: {value}")).unwrap();
            let mut config = Config::default();
            settings.apply_to(&mut config, Path::new("."));
            assert_eq!(config.minimum_release_age, Some(minutes));
        }
    }
}

#[test]
fn age_policy_rejects_invalid_durations_and_unknown_keys() {
    for value in [
        "-1",
        "3s",
        "1.5d",
        "18446744073709551615w",
        "{min: 3y}",
        "{minimum: 2d}",
        "{onFail: fallback}",
        "{onFail: {missingTime: ignore}}",
        "{onFail: {tooNew: warn}}",
    ] {
        assert!(
            serde_saphyr::from_str::<WorkspaceSettings>(&format!("agePolicy: {value}")).is_err(),
            "{value}",
        );
    }
}

#[test]
fn age_policy_preserves_implicit_minimum_and_overrides_flat_options() {
    let settings: WorkspaceSettings = serde_saphyr::from_str("minimumReleaseAgeIgnoreMissingTime: true\nagePolicy: {onFail: {missingTime: error}, exclude: [example], unused: prune}").unwrap();
    let mut config = Config::default();
    settings.apply_to(&mut config, Path::new("."));
    assert_eq!(config.minimum_release_age, Config::default().minimum_release_age);
    assert_eq!(config.minimum_release_age_strict, None);
    assert!(!config.minimum_release_age_ignore_missing_time);
    assert!(config.minimum_release_age_exclude_prune);
    assert_eq!(config.minimum_release_age_exclude, Some(vec!["example".to_string()]));
}

#[test]
fn registry_missing_time_only_affects_the_declared_url() {
    let settings: WorkspaceSettings = serde_saphyr::from_str("agePolicy: {onFail: error}\nregistries:\n  https://mirror.example.org/private/: {missingTime: warn}").unwrap();
    let mut config = Config::default();
    settings.apply_to(&mut config, Path::new("."));
    let allows = |url| {
        pnpm_resolving_resolver_base::allow_missing_release_time(
            Some(&config.registry_options_by_url),
            url,
            config.minimum_release_age_ignore_missing_time,
        )
    };
    assert!(allows("https://mirror.example.org/private"));
    assert!(!allows("https://mirror.example.org/"));
    assert!(!allows("https://registry.npmjs.org/"));
}

#[test]
fn registry_metadata_options_preserve_a_global_missing_time_action() {
    let mut config = Config::default();
    for field in ["serverType: artifactory", "missingTime: error", "supportsTimeField: true"] {
        let settings: WorkspaceSettings = serde_saphyr::from_str(&format!(
            "registries:\n  https://mirror.example.org/: {{{field}}}\n",
        ))
        .unwrap();
        settings.apply_to(&mut config, Path::new("."));
    }
    let options = config.registry_options_by_url["https://mirror.example.org/"];
    assert_eq!(options.missing_time, Some(pnpm_lockfile::AgePolicyAction::Error));
    assert_eq!(options.supports_time_field, Some(true));
    assert_eq!(options.server_type, None);
}

#[test]
fn registry_missing_time_matches_the_npm_alias() {
    let settings: WorkspaceSettings =
        serde_saphyr::from_str("registries:\n  https://registry.npmjs.com/: {missingTime: error}")
            .unwrap();
    let mut config = Config::default();
    settings.apply_to(&mut config, Path::new("."));
    for registry in ["https://registry.npmjs.com", "https://registry.npmjs.org/"] {
        assert!(!pnpm_resolving_resolver_base::allow_missing_release_time(
            Some(&config.registry_options_by_url),
            registry,
            true,
        ));
    }
}
