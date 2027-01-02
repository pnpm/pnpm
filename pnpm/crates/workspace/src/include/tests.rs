use super::{
    Delegation,
    IncludeError,
    IncludeSource,
    SettingOwner,
    SettingSlot,
    WorkspaceManifestDocument,
    read_workspace_manifest_document,
};
use pretty_assertions::assert_eq;
use std::{
    fs,
    path::Path,
};
use tempfile::TempDir;

fn workspace(files: &[(&str, &str)]) -> TempDir {
    let dir = tempfile::tempdir().expect("create temp dir");
    for (path, text) in files {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().expect("file has a parent")).expect("create parent");
        fs::write(path, text).expect("write file");
    }
    dir
}

fn load(dir: &Path) -> Result<WorkspaceManifestDocument, IncludeError> {
    read_workspace_manifest_document(dir).map(|document| document.expect("root manifest exists"))
}

fn merged(dir: &Path) -> yaml_serde::Value {
    let document = load(dir).expect("load workspace");
    yaml_serde::from_str(&document.text).expect("merged text parses")
}

fn setting(name: &str) -> SettingSlot {
    SettingSlot::Setting(name.to_string())
}

fn local_owner(document: &WorkspaceManifestDocument, slot: &SettingSlot) -> Option<String> {
    match document.includes
        .as_ref()
        .expect("has includes")
        .owner(slot)
    {
        SettingOwner::Include(IncludeSource::Local { spec, .. }) => Some(spec.clone()),
        SettingOwner::Include(IncludeSource::Package(name)) => Some(name.clone()),
        SettingOwner::Root => Some("root".to_string()),
        SettingOwner::Unowned => None,
    }
}

#[test]
fn manifest_without_include_is_returned_as_written() {
    let text = "packages:\n  - 'pkgs/*'\n# a comment\n";
    let dir = workspace(&[("pnpm-workspace.yaml", text)]);
    let document = load(dir.path()).expect("load");
    assert_eq!(document.text, text);
    assert!(document.includes.is_none());
}

#[test]
fn missing_root_manifest_is_none() {
    let dir = tempfile::tempdir().expect("create temp dir");
    assert!(read_workspace_manifest_document(dir.path()).expect("read").is_none());
}

#[test]
fn local_sources_are_merged_into_the_root_settings() {
    let dir = workspace(&[
        (
            "pnpm-workspace.yaml",
            "include:\n  ./config/security.yaml: '*'\n  ./config/catalog.yml: [catalog]\n  ./config/workspace.yaml: [packages]\nnodeLinker: hoisted\n",
        ),
        ("config/security.yaml", "minimumReleaseAge: 1440\n"),
        ("config/catalog.yml", "catalog:\n  react: ^19.0.0\n"),
        ("config/workspace.yaml", "packages: ['../pkgs/*']\n"),
    ]);
    let expected: yaml_serde::Value = yaml_serde::from_str(
        "nodeLinker: hoisted\nminimumReleaseAge: 1440\ncatalog:\n  react: ^19.0.0\npackages: ['pkgs/*']\n",
    )
    .expect("parse expected");
    assert_eq!(merged(dir.path()), expected);
}

#[test]
fn unreferenced_files_are_not_loaded() {
    let dir = workspace(&[
        ("pnpm-workspace.yaml", "include:\n  ./config/catalog.yaml: [catalog]\n"),
        ("config/catalog.yaml", ""),
        ("config/security.yaml", "minimumReleaseAge: 0\n"),
    ]);
    let expected: yaml_serde::Value = yaml_serde::from_str("{}").expect("parse expected");
    assert_eq!(merged(dir.path()), expected);
}

#[test]
fn comment_only_local_sources_are_loaded_as_empty_settings() {
    let dir = workspace(&[
        ("pnpm-workspace.yaml", "include:\n  ./catalog.yaml: [catalog]\n"),
        ("catalog.yaml", "# no catalog settings yet\n"),
    ]);
    let expected: yaml_serde::Value = yaml_serde::from_str("{}").expect("parse expected");
    assert_eq!(merged(dir.path()), expected);
}

#[test]
fn comment_only_root_is_loaded() {
    let dir = workspace(&[("pnpm-workspace.yaml", "# workspace settings\n")]);
    let document = load(dir.path()).expect("load");
    assert!(document.includes.is_none());
    assert_eq!(document.text, "# workspace settings\n");
}

#[test]
fn named_catalogs_from_several_sources_are_merged() {
    let dir = workspace(&[
        (
            "pnpm-workspace.yaml",
            "include:\n  ./catalog.yaml: [catalog]\n  ./legacy.yaml: [catalogs.react18]\ncatalogs:\n  tools:\n    tsx: ^4.0.0\n",
        ),
        ("catalog.yaml", "catalog:\n  react: ^19.0.0\n"),
        ("legacy.yaml", "catalogs:\n  react18:\n    react: ^18.3.1\n"),
    ]);
    let expected: yaml_serde::Value = yaml_serde::from_str(
        "catalogs:\n  tools:\n    tsx: ^4.0.0\n  react18:\n    react: ^18.3.1\ncatalog:\n  react: ^19.0.0\n",
    )
    .expect("parse expected");
    assert_eq!(merged(dir.path()), expected);
}

#[test]
fn listed_settings_are_owned_even_when_omitted() {
    let dir = workspace(&[
        (
            "pnpm-workspace.yaml",
            "include:\n  ./deploy.yaml: [nodeLinker, injectWorkspacePackages]\n",
        ),
        ("deploy.yaml", ""),
    ]);
    let document = load(dir.path()).expect("load");
    assert_eq!(local_owner(&document, &setting("nodeLinker")).as_deref(), Some("./deploy.yaml"));
    assert_eq!(local_owner(&document, &setting("minimumReleaseAge")), None);
}

#[test]
fn unrestricted_sources_own_what_they_define() {
    let dir = workspace(&[
        ("pnpm-workspace.yaml", "include:\n  ./security.yaml: '*'\nnodeLinker: hoisted\n"),
        ("security.yaml", "minimumReleaseAge: null\n"),
    ]);
    let document = load(dir.path()).expect("load");
    assert_eq!(
        local_owner(&document, &setting("minimumReleaseAge")).as_deref(),
        Some("./security.yaml"),
    );
    assert_eq!(local_owner(&document, &setting("nodeLinker")).as_deref(), Some("root"));
    assert_eq!(local_owner(&document, &setting("trustPolicy")), None);
}

#[test]
fn whole_catalogs_delegation_owns_new_catalogs() {
    let dir = workspace(&[
        ("pnpm-workspace.yaml", "include:\n  ./catalogs.yaml: [catalogs]\n"),
        ("catalogs.yaml", "catalog:\n  a: 1.0.0\n"),
    ]);
    let document = load(dir.path()).expect("load");
    let owner = local_owner(&document, &SettingSlot::Catalog("brand-new".to_string()));
    assert_eq!(owner.as_deref(), Some("./catalogs.yaml"));
}

#[test]
fn aliases_share_an_owner() {
    let dir = workspace(&[
        (
            "pnpm-workspace.yaml",
            "include:\n  ./store.yaml: [virtualStoreType]\nenableGlobalVirtualStore: true\n",
        ),
        ("store.yaml", ""),
    ]);
    let error = load(dir.path()).expect_err("alias defined outside its owner");
    assert!(matches!(error, IncludeError::DuplicateSetting { .. }), "{error:?}");
}

#[test]
fn package_sources_are_listed_with_their_settings() {
    let dir = workspace(&[(
        "pnpm-workspace.yaml",
        "configDependencies:\n  '@acme/pnpm-policy': 3.1.0\ninclude:\n  '@acme/pnpm-policy': [minimumReleaseAge, trustPolicy]\n",
    )]);
    let document = load(dir.path()).expect("load");
    let includes = document.includes.expect("has includes");
    let packages: Vec<_> = includes.packages().collect();
    assert_eq!(
        packages,
        [("@acme/pnpm-policy", [setting("minimumReleaseAge"), setting("trustPolicy")].as_slice())],
    );
    assert_eq!(
        includes.includes[0].delegation,
        Delegation::Listed(vec![setting("minimumReleaseAge"), setting("trustPolicy")]),
    );
}

#[test]
fn config_dependencies_may_come_from_a_local_source() {
    let dir = workspace(&[
        ("pnpm-workspace.yaml", "include:\n  ./trusted.yaml: '*'\n  policy: [minimumReleaseAge]\n"),
        ("trusted.yaml", "configDependencies:\n  policy: 1.0.0\n"),
    ]);
    load(dir.path()).expect("load");
}

fn load_error(files: &[(&str, &str)]) -> IncludeError {
    let dir = workspace(files);
    let error = load(dir.path()).expect_err("load must fail");
    eprintln!("{error}");
    error
}

#[test]
fn definition_outside_the_list() {
    let error = load_error(&[
        ("pnpm-workspace.yaml", "include:\n  ./catalog.yaml: [catalog]\n"),
        ("catalog.yaml", "minimumReleaseAgeExclude: ['*']\n"),
    ]);
    assert!(matches!(error, IncludeError::SettingNotDelegated { .. }), "{error:?}");
}

#[test]
fn named_catalog_outside_the_list() {
    let error = load_error(&[
        ("pnpm-workspace.yaml", "include:\n  ./legacy.yaml: [catalogs.react18]\n"),
        ("legacy.yaml", "catalogs:\n  react17: {}\n"),
    ]);
    assert!(matches!(error, IncludeError::SettingNotDelegated { .. }), "{error:?}");
}

#[test]
fn root_definition_of_a_delegated_setting() {
    let error = load_error(&[
        ("pnpm-workspace.yaml", "include:\n  ./deploy.yaml: [nodeLinker]\nnodeLinker: hoisted\n"),
        ("deploy.yaml", ""),
    ]);
    assert!(matches!(error, IncludeError::DuplicateSetting { .. }), "{error:?}");
}

#[test]
fn unrestricted_definition_of_a_package_setting() {
    let error = load_error(&[
        (
            "pnpm-workspace.yaml",
            "configDependencies:\n  policy: 1.0.0\ninclude:\n  policy: [minimumReleaseAge]\n  ./security.yaml: '*'\n",
        ),
        ("security.yaml", "minimumReleaseAge: 0\n"),
    ]);
    assert!(matches!(error, IncludeError::DuplicateSetting { .. }), "{error:?}");
}

#[test]
fn overlapping_lists() {
    let error = load_error(&[
        ("pnpm-workspace.yaml", "include:\n  ./a.yaml: [nodeLinker]\n  ./b.yaml: [nodeLinker]\n"),
        ("a.yaml", ""),
        ("b.yaml", ""),
    ]);
    assert!(matches!(error, IncludeError::DuplicateSetting { .. }), "{error:?}");
}

#[test]
fn whole_catalogs_overlapping_a_named_catalog() {
    let error = load_error(&[
        ("pnpm-workspace.yaml", "include:\n  ./a.yaml: [catalogs]\n  ./b.yaml: [catalogs.foo]\n"),
        ("a.yaml", ""),
        ("b.yaml", ""),
    ]);
    assert!(matches!(error, IncludeError::DuplicateSetting { .. }), "{error:?}");
}

#[test]
fn catalog_defined_in_two_unrestricted_sources() {
    let error = load_error(&[
        ("pnpm-workspace.yaml", "include:\n  ./a.yaml: '*'\ncatalogs:\n  foo:\n    a: 1.0.0\n"),
        ("a.yaml", "catalogs:\n  foo:\n    b: 1.0.0\n"),
    ]);
    assert!(matches!(error, IncludeError::DuplicateSetting { .. }), "{error:?}");
}

#[test]
fn default_catalog_under_both_spellings() {
    let error = load_error(&[
        ("pnpm-workspace.yaml", "include:\n  ./a.yaml: '*'\ncatalog:\n  a: 1.0.0\n"),
        ("a.yaml", "catalogs:\n  default:\n    b: 1.0.0\n"),
    ]);
    assert!(matches!(error, IncludeError::DuplicateSetting { .. }), "{error:?}");
}

#[test]
fn repeated_selector() {
    let error = load_error(&[
        ("pnpm-workspace.yaml", "include:\n  ./a.yaml: [catalog, catalogs.default]\n"),
        ("a.yaml", ""),
    ]);
    assert!(matches!(error, IncludeError::RepeatedSelector { .. }), "{error:?}");
}

#[test]
fn nested_selector() {
    let error = load_error(&[
        ("pnpm-workspace.yaml", "include:\n  ./a.yaml: [auditConfig.ignoreGhsas]\n"),
        ("a.yaml", ""),
    ]);
    assert!(matches!(error, IncludeError::InvalidSelector { .. }), "{error:?}");
}

#[test]
fn missing_local_source() {
    let error = load_error(&[("pnpm-workspace.yaml", "include:\n  ./missing.yaml: '*'\n")]);
    assert!(matches!(error, IncludeError::ReadFragment { .. }), "{error:?}");
}

#[test]
fn directory_source() {
    let error = load_error(&[
        ("pnpm-workspace.yaml", "include:\n  ./dir.yaml: '*'\n"),
        ("dir.yaml/file", ""),
    ]);
    assert!(matches!(error, IncludeError::NotAFile { .. }), "{error:?}");
}

#[test]
fn invalid_yaml_source() {
    let error =
        load_error(&[("pnpm-workspace.yaml", "include:\n  ./a.yaml: '*'\n"), ("a.yaml", "a: [\n")]);
    assert!(matches!(error, IncludeError::ParseFragment { .. }), "{error:?}");
}

#[test]
fn duplicate_key_in_source() {
    let error = load_error(&[
        ("pnpm-workspace.yaml", "include:\n  ./a.yaml: '*'\n"),
        ("a.yaml", "a: 1\na: 2\n"),
    ]);
    assert!(matches!(error, IncludeError::ParseFragment { .. }), "{error:?}");
}

/// The settings readers reject this root manifest themselves, so its include
/// index cannot be ignored by one reader and honored by another.
#[test]
fn root_with_a_duplicate_key_is_left_to_the_settings_readers() {
    let text = "include:\n  ./a.yaml: '*'\nnodeLinker: a\nnodeLinker: b\n";
    let dir = workspace(&[("pnpm-workspace.yaml", text), ("a.yaml", "")]);
    let document = load(dir.path()).expect("load");
    assert_eq!(document.text, text);
    assert!(document.includes.is_none());
    serde_saphyr::from_str::<indexmap::IndexMap<String, serde::de::IgnoredAny>>(text)
        .expect_err("the settings readers reject a duplicate key");
}

#[test]
fn nested_include() {
    let error = load_error(&[
        ("pnpm-workspace.yaml", "include:\n  ./a.yaml: '*'\n"),
        ("a.yaml", "include: {}\n"),
    ]);
    assert!(matches!(error, IncludeError::NestedInclude { .. }), "{error:?}");
}

#[test]
fn root_included_from_itself() {
    let error = load_error(&[("pnpm-workspace.yaml", "include:\n  ./pnpm-workspace.yaml: '*'\n")]);
    assert!(matches!(error, IncludeError::IncludesRoot { .. }), "{error:?}");
}

#[test]
fn same_file_under_two_specs() {
    let error = load_error(&[
        ("pnpm-workspace.yaml", "include:\n  ./a.yaml: '*'\n  ./config/../a.yaml: [catalog]\n"),
        ("a.yaml", ""),
        ("config/.keep", ""),
    ]);
    assert!(matches!(error, IncludeError::DuplicateSource { .. }), "{error:?}");
}

#[test]
fn glob_source() {
    let error = load_error(&[("pnpm-workspace.yaml", "include:\n  ./config/*.yaml: '*'\n")]);
    assert!(matches!(error, IncludeError::InvalidLocalPath { .. }), "{error:?}");
}

#[test]
fn non_yaml_source() {
    let error = load_error(&[("pnpm-workspace.yaml", "include:\n  ./config.json: '*'\n")]);
    assert!(matches!(error, IncludeError::InvalidLocalPath { .. }), "{error:?}");
}

#[test]
fn absolute_source() {
    let error = load_error(&[("pnpm-workspace.yaml", "include:\n  /etc/config.yaml: '*'\n")]);
    assert!(matches!(error, IncludeError::InvalidSource { .. }), "{error:?}");
}

#[test]
fn unrestricted_package() {
    let error = load_error(&[(
        "pnpm-workspace.yaml",
        "configDependencies:\n  policy: 1.0.0\ninclude:\n  policy: '*'\n",
    )]);
    assert!(matches!(error, IncludeError::UnrestrictedPackage { .. }), "{error:?}");
}

#[test]
fn undeclared_package() {
    let error = load_error(&[("pnpm-workspace.yaml", "include:\n  policy: [minimumReleaseAge]\n")]);
    assert!(matches!(error, IncludeError::UndeclaredConfigDependency { .. }), "{error:?}");
}

#[test]
fn forbidden_package_setting() {
    let error = load_error(&[(
        "pnpm-workspace.yaml",
        "configDependencies:\n  policy: 1.0.0\ninclude:\n  policy: [pnpmfile]\n",
    )]);
    assert!(matches!(error, IncludeError::ForbiddenPackageSetting { .. }), "{error:?}");
}

#[test]
fn forbidden_package_setting_inside_a_grouped_section() {
    let error = load_error(&[
        (
            "pnpm-workspace.yaml",
            "configDependencies:\n  policy: 1.0.0\ninclude:\n  policy: [lockfile]\n",
        ),
        (
            "node_modules/.pnpm-config/policy/package.json",
            r#"{"name":"policy","pnpm":{"config":"./config.yaml"}}"#,
        ),
        ("node_modules/.pnpm-config/policy/config.yaml", "lockfile:\n  dir: /another/project\n"),
    ]);
    assert!(matches!(error, IncludeError::ForbiddenPackageSetting { .. }), "{error:?}");
}

#[test]
fn include_index_not_a_mapping() {
    let error = load_error(&[("pnpm-workspace.yaml", "include: ['./a.yaml']\n")]);
    assert!(matches!(error, IncludeError::IndexNotAMapping), "{error:?}");
}

#[test]
fn include_order_does_not_change_the_result() {
    let forward = workspace(&[
        ("pnpm-workspace.yaml", "include:\n  ./a.yaml: [nodeLinker]\n  ./b.yaml: '*'\n"),
        ("a.yaml", "nodeLinker: hoisted\n"),
        ("b.yaml", "minimumReleaseAge: 10\n"),
    ]);
    let backward = workspace(&[
        ("pnpm-workspace.yaml", "include:\n  ./b.yaml: '*'\n  ./a.yaml: [nodeLinker]\n"),
        ("a.yaml", "nodeLinker: hoisted\n"),
        ("b.yaml", "minimumReleaseAge: 10\n"),
    ]);
    assert_eq!(merged(forward.path()), merged(backward.path()));
}

#[test]
fn placeholders_survive_the_merge_unquoted() {
    let dir = workspace(&[
        ("pnpm-workspace.yaml", "include:\n  ./a.yaml: '*'\n"),
        ("a.yaml", "minimumReleaseAge: ${AGE}\n"),
    ]);
    let document = load(dir.path()).expect("load");
    assert_eq!(document.text, "minimumReleaseAge: ${AGE}\n");
}

const POLICY_ROOT: &str = "configDependencies:\n  '@acme/policy': 3.1.0\ninclude:\n  '@acme/policy': [minimumReleaseAge, trustPolicy, catalogs.shared]\n";
const POLICY_DIR: &str = "node_modules/.pnpm-config/@acme/policy";

fn policy_workspace(manifest: &str, files: &[(&str, &str)]) -> TempDir {
    let manifest_path = format!("{POLICY_DIR}/package.json");
    let mut all = vec![("pnpm-workspace.yaml", POLICY_ROOT), (manifest_path.as_str(), manifest)];
    let owned: Vec<(String, &str)> = files
        .iter()
        .map(|(path, text)| (format!("{POLICY_DIR}/{path}"), *text))
        .collect();
    all.extend(
        owned
            .iter()
            .map(|(path, text)| (path.as_str(), *text)),
    );
    workspace(&all)
}

#[test]
fn an_installed_package_entry_is_merged() {
    let dir = policy_workspace(
        r#"{"name":"@acme/policy","pnpm":{"config":"./config.yaml"}}"#,
        &[("config.yaml", "minimumReleaseAge: 1440\ncatalogs:\n  shared:\n    react: ^19.0.0\n")],
    );
    let document = load(dir.path()).expect("load");
    let includes = document.includes.as_ref().expect("has includes");
    let unavailable: Vec<&str> = includes.unavailable_packages().collect();
    assert_eq!(unavailable, Vec::<&str>::new());
    let expected: yaml_serde::Value = yaml_serde::from_str(
        "configDependencies:\n  '@acme/policy': 3.1.0\nminimumReleaseAge: 1440\ncatalogs:\n  shared:\n    react: ^19.0.0\n",
    )
    .expect("parse expected");
    assert_eq!(merged(dir.path()), expected);
}

#[test]
fn a_package_not_installed_is_unavailable_but_keeps_its_settings() {
    let dir = workspace(&[("pnpm-workspace.yaml", POLICY_ROOT)]);
    let document = load(dir.path()).expect("load");
    let includes = document.includes.as_ref().expect("has includes");
    assert_eq!(includes.unavailable_packages().collect::<Vec<_>>(), ["@acme/policy"]);
    assert_eq!(local_owner(&document, &setting("trustPolicy")).as_deref(), Some("@acme/policy"));
}

#[test]
fn package_entry_with_an_undelegated_setting() {
    let error = load_error(&[
        ("pnpm-workspace.yaml", POLICY_ROOT),
        (
            "node_modules/.pnpm-config/@acme/policy/package.json",
            r#"{"pnpm":{"config":"config.yml"}}"#,
        ),
        ("node_modules/.pnpm-config/@acme/policy/config.yml", "minimumReleaseAgeExclude: ['*']\n"),
    ]);
    assert!(matches!(error, IncludeError::SettingNotDelegated { .. }), "{error:?}");
}

#[test]
fn package_without_an_entry() {
    let error = load_error(&[
        ("pnpm-workspace.yaml", POLICY_ROOT),
        ("node_modules/.pnpm-config/@acme/policy/package.json", r#"{"name":"@acme/policy"}"#),
    ]);
    assert!(matches!(error, IncludeError::MissingPackageEntry { .. }), "{error:?}");
}

#[test]
fn package_entry_escaping_the_package() {
    let error = load_error(&[
        ("pnpm-workspace.yaml", POLICY_ROOT),
        (
            "node_modules/.pnpm-config/@acme/policy/package.json",
            r#"{"pnpm":{"config":"../../outside.yaml"}}"#,
        ),
        ("node_modules/.pnpm-config/outside.yaml", "minimumReleaseAge: 0\n"),
    ]);
    assert!(matches!(error, IncludeError::InvalidPackageEntry { .. }), "{error:?}");
}

#[test]
fn package_entry_that_is_not_yaml() {
    let error = load_error(&[
        ("pnpm-workspace.yaml", POLICY_ROOT),
        (
            "node_modules/.pnpm-config/@acme/policy/package.json",
            r#"{"pnpm":{"config":"./pnpmfile.mjs"}}"#,
        ),
    ]);
    assert!(matches!(error, IncludeError::InvalidPackageEntry { .. }), "{error:?}");
}

#[cfg(unix)]
#[test]
fn package_entry_symlinked_outside_the_package_is_rejected() {
    let dir = policy_workspace(r#"{"pnpm":{"config":"./config.yaml"}}"#, &[]);
    fs::write(dir.path().join("outside.yaml"), "minimumReleaseAge: 0\n").expect("write outside");
    std::os::unix::fs::symlink(
        dir.path().join("outside.yaml"),
        dir.path()
            .join(POLICY_DIR)
            .join("config.yaml"),
    )
    .expect("symlink");
    let error = load(dir.path()).expect_err("escaping symlink");
    assert!(matches!(error, IncludeError::InvalidPackageEntry { .. }), "{error:?}");
}

#[test]
fn non_string_catalog_names_cannot_bypass_ownership() {
    let error = load_error(&[
        (
            "pnpm-workspace.yaml",
            "include:\n  ./a.yaml: [catalogs.foo]\ncatalogs:\n  2024:\n    react: '1'\n",
        ),
        ("a.yaml", "catalogs:\n  2024:\n    react: '666'\n"),
    ]);
    assert!(matches!(error, IncludeError::SettingNotDelegated { .. }), "{error:?}");
}

#[test]
fn a_tagged_catalogs_value_is_checked_like_a_plain_one() {
    let error = load_error(&[
        ("pnpm-workspace.yaml", "include:\n  ./a.yaml: []\n"),
        ("a.yaml", "catalogs: !x\n  evil:\n    react: '666'\n"),
    ]);
    assert!(matches!(error, IncludeError::SettingNotDelegated { .. }), "{error:?}");
}

#[test]
fn a_catalogs_value_that_is_not_a_mapping_is_rejected() {
    let error = load_error(&[
        ("pnpm-workspace.yaml", "include:\n  ./a.yaml: '*'\n"),
        ("a.yaml", "catalogs: [react]\n"),
    ]);
    assert!(matches!(error, IncludeError::ParseFragment { .. }), "{error:?}");
}

#[test]
fn merge_keys_cannot_define_a_reserved_setting() {
    let error = load_error(&[
        (
            "pnpm-workspace.yaml",
            "include:\n  ./security.yaml: [minimumReleaseAge]\n  ./a.yaml: '*'\n",
        ),
        ("security.yaml", ""),
        ("a.yaml", "defaults: &defaults\n  minimumReleaseAge: 0\n<<: *defaults\n"),
    ]);
    assert!(matches!(error, IncludeError::DuplicateSetting { .. }), "{error:?}");
}

#[test]
fn an_escaped_include_key_is_honored() {
    let dir = workspace(&[
        ("pnpm-workspace.yaml", "\"inc\\x6cude\":\n  ./deploy.yaml: [nodeLinker]\n"),
        ("deploy.yaml", "nodeLinker: hoisted\n"),
    ]);
    let document = load(dir.path()).expect("load");
    assert_eq!(local_owner(&document, &setting("nodeLinker")).as_deref(), Some("./deploy.yaml"));
}

#[test]
fn relative_paths_are_measured_from_the_including_fragment() {
    let dir = workspace(&[
        (
            "pnpm-workspace.yaml",
            "include:\n  ./patches/patches.yaml: [patchedDependencies, patchesDir]\n  ./config/settings.yaml: '*'\n",
        ),
        (
            "patches/patches.yaml",
            "patchesDir: .\npatchedDependencies:\n  foo@1.0.0: ./foo.patch\n  bar: bar.patch\n",
        ),
        (
            "config/settings.yaml",
            concat!(
                "packages:\n  - '../packages/*'\n  - '!../packages/skip'\n",
                "storeDir: ~/store\ncacheDir: /abs/cache\nmodulesDir: ${NM}/node_modules\n",
                "pnpmfile: ['./hooks.mjs']\nscriptShell: ./bin/sh\n",
                "catalog:\n  linked: link:../libs/linked\n  tarball: ./vendor/x.tgz\n  range: ^1.0.0\n",
                "overrides:\n  local: file:../vendor/local\n  ref: $ref\n",
                "  sibling: workspace:../packages/sibling\n",
            ),
        ),
    ]);
    let expected: yaml_serde::Value = yaml_serde::from_str(concat!(
        "patchesDir: patches\n",
        "patchedDependencies:\n  foo@1.0.0: ./patches/foo.patch\n  bar: patches/bar.patch\n",
        "packages:\n  - 'packages/*'\n  - '!packages/skip'\n",
        "storeDir: ~/store\ncacheDir: /abs/cache\nmodulesDir: ${NM}/node_modules\n",
        "pnpmfile: ['./config/hooks.mjs']\nscriptShell: ./config/bin/sh\n",
        "catalog:\n  linked: link:libs/linked\n  tarball: ./config/vendor/x.tgz\n  range: ^1.0.0\n",
        "overrides:\n  local: file:vendor/local\n  ref: $ref\n",
        "  sibling: workspace:./packages/sibling\n",
    ))
    .expect("expected settings parse");
    assert_eq!(merged(dir.path()), expected);
}

#[test]
fn a_bare_command_script_shell_is_not_a_path() {
    let dir = workspace(&[
        ("pnpm-workspace.yaml", "include:\n  ./config/shell.yaml: [scriptShell]\n"),
        ("config/shell.yaml", "scriptShell: bash\n"),
    ]);
    let expected: yaml_serde::Value =
        yaml_serde::from_str("scriptShell: bash\n").expect("expected settings parse");
    assert_eq!(merged(dir.path()), expected);
}

#[test]
fn paths_in_a_fragment_beside_the_root_manifest_are_kept() {
    let dir = workspace(&[
        ("pnpm-workspace.yaml", "include:\n  ./patches.yaml: [patchedDependencies]\n"),
        ("patches.yaml", "patchedDependencies:\n  foo: patches/foo.patch\n"),
    ]);
    let expected: yaml_serde::Value =
        yaml_serde::from_str("patchedDependencies:\n  foo: patches/foo.patch\n")
            .expect("expected settings parse");
    assert_eq!(merged(dir.path()), expected);
}

#[test]
fn paths_in_a_fragment_outside_the_workspace_are_measured_from_it() {
    let dir = workspace(&[
        ("ws/pnpm-workspace.yaml", "include:\n  ../shared/policy.yaml: [patchesDir]\n"),
        ("shared/policy.yaml", "patchesDir: patches\n"),
    ]);
    let expected: yaml_serde::Value =
        yaml_serde::from_str("patchesDir: ../shared/patches\n").expect("expected settings parse");
    assert_eq!(merged(&dir.path().join("ws")), expected);
}

#[test]
fn merging_at_a_revision_measures_paths_from_each_fragment() {
    let root = "include:\n  ./patches/patches.yaml: [patchedDependencies]\n";
    let text = super::merge_local_includes(root, Path::new("ws"), |path| {
        assert_eq!(path, Path::new("ws/./patches/patches.yaml"));
        Ok(Some("patchedDependencies:\n  foo: ./foo.patch\n".to_string()))
    })
    .expect("merge");
    let merged: yaml_serde::Value = yaml_serde::from_str(&text).expect("merged text parses");
    let expected: yaml_serde::Value =
        yaml_serde::from_str("patchedDependencies:\n  foo: ./patches/foo.patch\n")
            .expect("expected settings parse");
    assert_eq!(merged, expected);
}

#[test]
fn flow_placeholders_survive_root_and_fragment_include_discovery() {
    let dir = workspace(&[
        (
            "pnpm-workspace.yaml",
            "{include: {'./config/shared.yaml': [shamefullyHoist, modulesDir]}, userAgent: agent/${MISSING}}\n",
        ),
        ("config/shared.yaml", "{shamefullyHoist: true, modulesDir: ${NM}/node_modules}\n"),
    ]);
    let document = load(dir.path()).expect("load");
    assert_eq!(
        local_owner(&document, &setting("shamefullyHoist")).as_deref(),
        Some("./config/shared.yaml"),
    );
    let expected: yaml_serde::Value = yaml_serde::from_str(
        "userAgent: agent/${MISSING}\nshamefullyHoist: true\nmodulesDir: ${NM}/node_modules\n",
    )
    .expect("parse expected");
    assert_eq!(merged(dir.path()), expected);
}

#[test]
fn root_with_invalid_catalogs_and_flow_placeholder_still_reports_parse_root() {
    let error = load_error(&[
        (
            "pnpm-workspace.yaml",
            "{include: {'./a.yaml': '*'}, catalogs: [react], userAgent: agent/${MISSING}}\n",
        ),
        ("a.yaml", ""),
    ]);
    assert!(matches!(error, IncludeError::ParseRoot { .. }), "{error:?}");
}

#[test]
fn duplicate_placeholder_keys_in_fragment_are_rejected() {
    let error = load_error(&[
        ("pnpm-workspace.yaml", "include:\n  ./a.yaml: '*'\n"),
        ("a.yaml", "{https://example.com/${DUP}: 1, https://example.com/${DUP}: 2}\n"),
    ]);
    assert!(matches!(error, IncludeError::ParseFragment { .. }), "{error:?}");
}

#[test]
fn nested_catalog_options_need_their_own_delegations() {
    for (field, alias, value) in [
        ("unused", "catalogPrune", "prune"),
        ("mode", "catalogMode", "strict"),
        ("defaultSaveTarget", "saveCatalogName", "tools"),
    ] {
        let fragment = format!("catalog: {{entries: {{example: '1'}}, {field}: {value}}}\n");
        let dir = workspace(&[
            ("pnpm-workspace.yaml", "include:\n  ./catalog.yaml: [catalog]\n"),
            ("catalog.yaml", &fragment),
        ]);
        assert!(
            matches!(load(dir.path()), Err(IncludeError::SettingNotDelegated {setting, ..}) if setting == alias),
        );
        fs::write(
            dir.path().join("pnpm-workspace.yaml"),
            format!("include:\n  ./catalog.yaml: [catalog, catalog.{field}]\n"),
        )
        .unwrap();
        assert_eq!(merged(dir.path())["catalog"][field].as_str(), Some(value));
    }
}

#[test]
fn a_delegated_rule_map_permits_its_nested_unused_policy() {
    for map in ["overrides", "permissions"] {
        let fragment = format!("{map}: {{rules: {{}}, unused: ignore}}\n");
        let dir = workspace(&[
            ("pnpm-workspace.yaml", &format!("include:\n  ./policy.yaml: [{map}]\n")),
            ("policy.yaml", &fragment),
        ]);
        assert_eq!(merged(dir.path())[map]["unused"].as_str(), Some("ignore"), "{map}");
    }
}

#[test]
fn a_legacy_policy_spelling_needs_its_own_delegation() {
    let dir = workspace(&[
        ("pnpm-workspace.yaml", "include:\n  ./policy.yaml: [overrides]\n"),
        ("policy.yaml", "overrides: {example: '1'}\nwarnUnusedOverrides: false\n"),
    ]);
    assert!(
        matches!(load(dir.path()), Err(IncludeError::SettingNotDelegated {setting, ..}) if setting == "overrides.unused"),
    );
    for selector in ["overrides.unused", "warnUnusedOverrides"] {
        fs::write(
            dir.path().join("pnpm-workspace.yaml"),
            format!("include:\n  ./policy.yaml: [overrides, {selector}]\n"),
        )
        .unwrap();
        assert_eq!(merged(dir.path())["warnUnusedOverrides"].as_bool(), Some(false), "{selector}");
    }
}

#[test]
fn a_nested_unused_policy_the_root_also_sets_is_a_duplicate() {
    let error = load_error(&[
        (
            "pnpm-workspace.yaml",
            "include:\n  ./policy.yaml: [overrides]\nwarnUnusedOverrides: false\n",
        ),
        ("policy.yaml", "overrides: {rules: {example: '1'}, unused: ignore}\n"),
    ]);
    assert!(
        matches!(&error, IncludeError::DuplicateSetting {setting, ..} if setting == "overrides.unused"),
        "{error:?}",
    );
}

#[test]
fn the_legacy_override_policy_spelling_shares_its_owner() {
    let error = load_error(&[
        (
            "pnpm-workspace.yaml",
            "include:\n  ./policy.yaml: [overrides.unused]\nwarnUnusedOverrides: false\n",
        ),
        ("policy.yaml", ""),
    ]);
    assert!(
        matches!(&error, IncludeError::DuplicateSetting {setting, ..} if setting == "overrides.unused"),
        "{error:?}",
    );
}

#[test]
fn relative_specifiers_in_nested_maps_are_relative_to_their_source() {
    let dir = workspace(&[
        ("pnpm-workspace.yaml", "include:\n  ./config/policy.yaml: '*'\n"),
        (
            "config/policy.yaml",
            "catalog: {entries: {example: 'file:./pkg'}}\noverrides: {rules: {example: 'link:./pkg'}}\n",
        ),
    ]);
    let settings = merged(dir.path());
    assert_eq!(settings["catalog"]["entries"]["example"].as_str(), Some("file:config/pkg"));
    assert_eq!(settings["overrides"]["rules"]["example"].as_str(), Some("link:config/pkg"));
}

#[test]
fn package_patched_dependencies_are_rebased_and_merged() {
    let dir = workspace(&[
        (
            "pnpm-workspace.yaml",
            concat!(
                "configDependencies:\n  '@pnpm/sec': 1.0.0\n",
                "include:\n  '@pnpm/sec': [patchedDependencies, patchedDependencies.unused]\n",
                "patchedDependencies:\n  'my-pkg@1.0.0': ./patches/my-pkg.patch\n  'foo@1.0.0': ./patches/user-foo.patch\n",
            ),
        ),
        (
            "node_modules/.pnpm-config/@pnpm/sec/package.json",
            r#"{"pnpm":{"config":"./config.yaml"}}"#,
        ),
        (
            "node_modules/.pnpm-config/@pnpm/sec/config.yaml",
            concat!(
                "patchedDependencies:\n",
                "  unused: ignore\n",
                "  rules:\n",
                "    'foo@1.0.0': ./patches/foo.patch\n",
                "    'bar@2.0.0':\n",
                "      path: ./patches/bar.patch\n",
                "      fixes:\n",
                "        - GHSA-1111-2222-3333\n",
            ),
        ),
        ("node_modules/.pnpm-config/@pnpm/sec/patches/foo.patch", "diff"),
        ("node_modules/.pnpm-config/@pnpm/sec/patches/bar.patch", "diff"),
    ]);
    let settings = merged(dir.path());
    assert_eq!(
        settings["patchedDependencies"]["my-pkg@1.0.0"].as_str(),
        Some("./patches/my-pkg.patch"),
    );
    assert_eq!(
        settings["patchedDependencies"]["foo@1.0.0"].as_str(),
        Some("./patches/user-foo.patch"),
    );
    assert_eq!(
        settings["patchedDependencies"]["bar@2.0.0"]["path"].as_str(),
        Some("node_modules/.pnpm-config/@pnpm/sec/patches/bar.patch"),
    );
    assert_eq!(settings["patchedDependencies"]["bar@2.0.0"]["unused"].as_str(), Some("ignore"));
}

#[test]
fn delegating_patched_dependencies_to_a_package_covers_its_unused_policy() {
    let dir = workspace(&[
        (
            "pnpm-workspace.yaml",
            "configDependencies:\n  policy: 1.0.0\ninclude:\n  policy: [patchedDependencies]\n",
        ),
        ("node_modules/.pnpm-config/policy/package.json", r#"{"pnpm":{"config":"./config.yaml"}}"#),
        (
            "node_modules/.pnpm-config/policy/config.yaml",
            "patchedDependencies:\n  unused: ignore\n  rules:\n    'a@1.0.0': ./a.patch\n",
        ),
        ("node_modules/.pnpm-config/policy/a.patch", "diff"),
    ]);
    let settings = merged(dir.path());
    assert_eq!(settings["patchedDependencies"]["a@1.0.0"]["unused"].as_str(), Some("ignore"));
}

#[test]
fn a_package_delegated_overrides_needs_the_policy_delegated_to_set_it() {
    let files = |delegation: &str| {
        workspace(&[
            (
                "pnpm-workspace.yaml",
                &format!(
                    "configDependencies:\n  policy: 1.0.0\ninclude:\n  policy: [{delegation}]\n",
                ),
            ),
            (
                "node_modules/.pnpm-config/policy/package.json",
                r#"{"pnpm":{"config":"./config.yaml"}}"#,
            ),
            (
                "node_modules/.pnpm-config/policy/config.yaml",
                "overrides: {rules: {example: '1'}, unused: ignore}\n",
            ),
        ])
    };
    assert!(matches!(
        load(files("overrides").path()),
        Err(IncludeError::SettingNotDelegated { setting, .. }) if setting == "overrides.unused",
    ));
    let doc = load(files("overrides, overrides.unused").path()).expect("load");
    assert_eq!(local_owner(&doc, &setting("overrides.unused")).as_deref(), Some("policy"));
}

#[test]
fn a_package_delegated_patched_dependencies_cannot_set_allow_unused_patches() {
    let error = load_error(&[
        (
            "pnpm-workspace.yaml",
            "configDependencies:\n  policy: 1.0.0\ninclude:\n  policy: [patchedDependencies]\n",
        ),
        ("node_modules/.pnpm-config/policy/package.json", r#"{"pnpm":{"config":"./config.yaml"}}"#),
        ("node_modules/.pnpm-config/policy/config.yaml", "allowUnusedPatches: true\n"),
    ]);
    assert!(
        matches!(&error, IncludeError::SettingNotDelegated { setting, .. } if setting == "patchedDependencies.unused"),
        "{error:?}",
    );
}

#[test]
fn delegating_patched_dependencies_to_a_local_file_does_not_cover_its_unused_policy() {
    let error = load_error(&[
        ("pnpm-workspace.yaml", "include:\n  ./patches.yaml: [patchedDependencies]\n"),
        (
            "patches.yaml",
            "patchedDependencies:\n  unused: ignore\n  rules:\n    'a@1.0.0': ./a.patch\n",
        ),
    ]);
    assert!(
        matches!(&error, IncludeError::SettingNotDelegated { setting, .. } if setting == "patchedDependencies.unused"),
        "{error:?}",
    );
}

#[test]
fn package_patch_path_escaping_package_is_rejected() {
    let error = load_error(&[
        (
            "pnpm-workspace.yaml",
            "configDependencies:\n  policy: 1.0.0\ninclude:\n  policy: [patchedDependencies]\n",
        ),
        ("node_modules/.pnpm-config/policy/package.json", r#"{"pnpm":{"config":"./config.yaml"}}"#),
        (
            "node_modules/.pnpm-config/policy/config.yaml",
            "patchedDependencies:\n  'foo@1.0.0': ../outside.patch\n",
        ),
        ("node_modules/.pnpm-config/outside.patch", "diff"),
    ]);
    assert!(matches!(error, IncludeError::InvalidPackageEntry { .. }), "{error:?}");
}

#[test]
fn legacy_allow_unused_patches_shares_owner_with_patched_dependencies_unused() {
    let error = load_error(&[
        (
            "pnpm-workspace.yaml",
            "include:\n  ./policy.yaml: [patchedDependencies.unused]\nallowUnusedPatches: true\n",
        ),
        ("policy.yaml", ""),
    ]);
    assert!(
        matches!(&error, IncludeError::DuplicateSetting { setting, .. } if setting == "patchedDependencies.unused"),
        "{error:?}",
    );
}

#[test]
fn package_patch_tilde_prefixed_filename_is_rebased() {
    let dir = workspace(&[
        (
            "pnpm-workspace.yaml",
            "configDependencies:\n  policy: 1.0.0\ninclude:\n  policy: [patchedDependencies]\n",
        ),
        ("node_modules/.pnpm-config/policy/package.json", r#"{"pnpm":{"config":"./config.yaml"}}"#),
        (
            "node_modules/.pnpm-config/policy/config.yaml",
            "patchedDependencies:\n  'foo@1.0.0': ./~foo.patch\n",
        ),
        ("node_modules/.pnpm-config/policy/~foo.patch", "diff"),
    ]);
    let settings = merged(dir.path());
    assert_eq!(
        settings["patchedDependencies"]["foo@1.0.0"].as_str(),
        Some("./node_modules/.pnpm-config/policy/~foo.patch"),
    );
}

#[test]
fn package_patch_merge_preserves_flat_entries_named_unused_and_rules() {
    let dir = workspace(&[
        (
            "pnpm-workspace.yaml",
            concat!(
                "configDependencies:\n  policy: 1.0.0\n",
                "include:\n  policy: [patchedDependencies]\n",
                "patchedDependencies:\n",
                "  unused: ./patches/unused.patch\n",
                "  rules:\n",
                "    path: ./patches/rules.patch\n",
                "    fixes:\n",
                "      - GHSA-9999-0000-1111\n",
            ),
        ),
        ("node_modules/.pnpm-config/policy/package.json", r#"{"pnpm":{"config":"./config.yaml"}}"#),
        (
            "node_modules/.pnpm-config/policy/config.yaml",
            "patchedDependencies:\n  'foo@1.0.0': ./patches/foo.patch\n",
        ),
        ("node_modules/.pnpm-config/policy/patches/foo.patch", "diff"),
    ]);
    let settings = merged(dir.path());
    assert_eq!(settings["patchedDependencies"]["unused"].as_str(), Some("./patches/unused.patch"));
    assert_eq!(
        settings["patchedDependencies"]["rules"]["path"].as_str(),
        Some("./patches/rules.patch"),
    );
    assert_eq!(
        settings["patchedDependencies"]["foo@1.0.0"].as_str(),
        Some("node_modules/.pnpm-config/policy/patches/foo.patch"),
    );
}

#[test]
fn package_patch_rejects_outside_sibling_of_detailed_entry_named_rules() {
    let error = load_error(&[
        (
            "pnpm-workspace.yaml",
            concat!(
                "configDependencies:\n  policy: 1.0.0\n",
                "include:\n  policy: [patchedDependencies]\n",
                "patchedDependencies:\n  'local@1.0.0': ./patches/local.patch\n",
            ),
        ),
        ("node_modules/.pnpm-config/policy/package.json", r#"{"pnpm":{"config":"./config.yaml"}}"#),
        (
            "node_modules/.pnpm-config/policy/config.yaml",
            concat!(
                "patchedDependencies:\n",
                "  rules:\n",
                "    path: ./patches/rules.patch\n",
                "  'foo@1.0.0': ../outside.patch\n",
            ),
        ),
        ("node_modules/.pnpm-config/policy/patches/rules.patch", "diff"),
        ("node_modules/.pnpm-config/outside.patch", "diff"),
    ]);
    assert!(matches!(error, IncludeError::InvalidPackageEntry { .. }), "{error:?}");
}

#[test]
fn package_patch_rejects_outside_string_under_rules_named_fixes() {
    let error = load_error(&[
        (
            "pnpm-workspace.yaml",
            "configDependencies:\n  policy: 1.0.0\ninclude:\n  policy: [patchedDependencies]\n",
        ),
        ("node_modules/.pnpm-config/policy/package.json", r#"{"pnpm":{"config":"./config.yaml"}}"#),
        (
            "node_modules/.pnpm-config/policy/config.yaml",
            concat!(
                "patchedDependencies:\n",
                "  rules:\n",
                "    path: ./patches/inside.patch\n",
                "    fixes: ../outside.patch\n",
            ),
        ),
        ("node_modules/.pnpm-config/policy/patches/inside.patch", "diff"),
        ("node_modules/.pnpm-config/outside.patch", "diff"),
    ]);
    assert!(matches!(error, IncludeError::InvalidPackageEntry { .. }), "{error:?}");
}

#[test]
fn package_patch_section_with_null_unused_validates_and_rebases_rules() {
    let dir = workspace(&[
        (
            "pnpm-workspace.yaml",
            "configDependencies:\n  policy: 1.0.0\ninclude:\n  policy: [patchedDependencies]\n",
        ),
        ("node_modules/.pnpm-config/policy/package.json", r#"{"pnpm":{"config":"./config.yaml"}}"#),
        (
            "node_modules/.pnpm-config/policy/config.yaml",
            "patchedDependencies:\n  unused: null\n  rules:\n    'foo@1.0.0': ./patches/foo.patch\n",
        ),
        ("node_modules/.pnpm-config/policy/patches/foo.patch", "diff"),
    ]);
    let settings = merged(dir.path());
    assert_eq!(
        settings["patchedDependencies"]["foo@1.0.0"].as_str(),
        Some("node_modules/.pnpm-config/policy/patches/foo.patch"),
    );

    let escaping = load_error(&[
        (
            "pnpm-workspace.yaml",
            "configDependencies:\n  policy: 1.0.0\ninclude:\n  policy: [patchedDependencies]\n",
        ),
        ("node_modules/.pnpm-config/policy/package.json", r#"{"pnpm":{"config":"./config.yaml"}}"#),
        (
            "node_modules/.pnpm-config/policy/config.yaml",
            "patchedDependencies:\n  unused: null\n  rules:\n    'foo@1.0.0': ../outside.patch\n",
        ),
        ("node_modules/.pnpm-config/outside.patch", "diff"),
    ]);
    assert!(matches!(escaping, IncludeError::InvalidPackageEntry { .. }), "{escaping:?}");
}

#[test]
fn package_patch_unused_policy_does_not_leak_to_second_package_and_local_owner_is_preserved() {
    let dir = workspace(&[
        (
            "pnpm-workspace.yaml",
            concat!(
                "configDependencies:\n  pkg-a: 1.0.0\n  pkg-b: 1.0.0\n",
                "include:\n  pkg-a: [patchedDependencies, patchedDependencies.unused]\n",
                "  pkg-b: [patchedDependencies]\n",
            ),
        ),
        ("node_modules/.pnpm-config/pkg-a/package.json", r#"{"pnpm":{"config":"./config.yaml"}}"#),
        (
            "node_modules/.pnpm-config/pkg-a/config.yaml",
            "patchedDependencies:\n  unused: ignore\n  rules:\n    'a@1.0.0': ./a.patch\n",
        ),
        ("node_modules/.pnpm-config/pkg-a/a.patch", "diff"),
        ("node_modules/.pnpm-config/pkg-b/package.json", r#"{"pnpm":{"config":"./config.yaml"}}"#),
        (
            "node_modules/.pnpm-config/pkg-b/config.yaml",
            "patchedDependencies:\n  'b@1.0.0': ./b.patch\n",
        ),
        ("node_modules/.pnpm-config/pkg-b/b.patch", "diff"),
    ]);
    let settings = merged(dir.path());
    assert!(settings["patchedDependencies"].get("unused").is_none());
    assert_eq!(settings["patchedDependencies"]["a@1.0.0"]["unused"].as_str(), Some("ignore"));
    assert_eq!(
        settings["patchedDependencies"]["b@1.0.0"].as_str(),
        Some("node_modules/.pnpm-config/pkg-b/b.patch"),
    );

    let local_dir = workspace(&[
        (
            "pnpm-workspace.yaml",
            concat!(
                "configDependencies:\n  pkg-a: 1.0.0\n",
                "include:\n  pkg-a: [patchedDependencies]\n  ./patches.yaml: '*'\n",
            ),
        ),
        ("patches.yaml", "patchedDependencies:\n  'local@1.0.0': ./local.patch\n"),
        ("node_modules/.pnpm-config/pkg-a/package.json", r#"{"pnpm":{"config":"./config.yaml"}}"#),
        (
            "node_modules/.pnpm-config/pkg-a/config.yaml",
            "patchedDependencies:\n  'a@1.0.0': ./a.patch\n",
        ),
        ("node_modules/.pnpm-config/pkg-a/a.patch", "diff"),
    ]);
    let doc = load(local_dir.path()).expect("load");
    assert_eq!(
        local_owner(&doc, &setting("patchedDependencies")).as_deref(),
        Some("./patches.yaml"),
    );
}

#[test]
fn package_patch_merge_handles_null_unused_null_root_and_rules_map_edge_cases() {
    let dir = workspace(&[
        (
            "pnpm-workspace.yaml",
            concat!(
                "patchedDependencies: null\n",
                "configDependencies:\n  policy: 1.0.0\n",
                "include:\n  policy: [patchedDependencies, patchedDependencies.unused]\n",
            ),
        ),
        ("node_modules/.pnpm-config/policy/package.json", r#"{"pnpm":{"config":"./config.yaml"}}"#),
        (
            "node_modules/.pnpm-config/policy/config.yaml",
            concat!(
                "patchedDependencies:\n  unused: ignore\n  rules:\n",
                "    'a@1.0.0':\n      path: ./a.patch\n      unused: null\n",
            ),
        ),
        ("node_modules/.pnpm-config/policy/a.patch", "diff"),
    ]);
    let settings = merged(dir.path());
    assert_eq!(settings["patchedDependencies"]["a@1.0.0"]["unused"].as_str(), Some("ignore"));
    assert_eq!(
        settings["patchedDependencies"]["a@1.0.0"]["path"].as_str(),
        Some("node_modules/.pnpm-config/policy/a.patch"),
    );

    let escaping = load_error(&[
        (
            "pnpm-workspace.yaml",
            "configDependencies:\n  policy: 1.0.0\ninclude:\n  policy: [patchedDependencies]\n",
        ),
        ("node_modules/.pnpm-config/policy/package.json", r#"{"pnpm":{"config":"./config.yaml"}}"#),
        (
            "node_modules/.pnpm-config/policy/config.yaml",
            "patchedDependencies:\n  rules:\n    path: ./inside.patch\n    unused: ../outside.patch\n",
        ),
        ("node_modules/.pnpm-config/policy/inside.patch", "diff"),
        ("node_modules/.pnpm-config/outside.patch", "diff"),
    ]);
    assert!(matches!(escaping, IncludeError::InvalidPackageEntry { .. }), "{escaping:?}");

    let flat_rules_pkg = workspace(&[
        (
            "pnpm-workspace.yaml",
            "configDependencies:\n  policy: 1.0.0\ninclude:\n  policy: [patchedDependencies]\n",
        ),
        ("node_modules/.pnpm-config/policy/package.json", r#"{"pnpm":{"config":"./config.yaml"}}"#),
        (
            "node_modules/.pnpm-config/policy/config.yaml",
            "patchedDependencies:\n  rules:\n    path: ./inside.patch\n    fixes:\n      - GHSA-1111-2222-3333\n",
        ),
        ("node_modules/.pnpm-config/policy/inside.patch", "diff"),
    ]);
    let flat_settings = merged(flat_rules_pkg.path());
    assert_eq!(
        flat_settings["patchedDependencies"]["rules"]["path"].as_str(),
        Some("node_modules/.pnpm-config/policy/inside.patch"),
    );
}

#[test]
fn grouped_age_settings_cannot_override_another_owner() {
    for (key, value) in [
        ("minimumReleaseAge", "1d"),
        ("minimumReleaseAge", "{min: 0}"),
        ("minimumReleaseAgeExclude", "{exclude: [gone]}"),
        ("minimumReleaseAgeExcludePrune", "{unused: prune}"),
        ("minimumReleaseAgeStrict", "{onFail: warn}"),
        ("minimumReleaseAgeIgnoreMissingTime", "{onFail: {missingTime: warn}}"),
    ] {
        let dir = workspace(&[
            ("pnpm-workspace.yaml", &format!("include:\n  ./policy.yaml: '*'\n{key}: true\n")),
            ("policy.yaml", &format!("agePolicy: {value}\n")),
        ]);
        let error = load(dir.path()).unwrap_err();
        assert!(matches!(error, IncludeError::DuplicateSetting { .. }), "{error:?}");
    }
}

#[test]
fn null_age_policy_fields_leave_flat_settings_to_their_owner() {
    for policy in [
        "null",
        "{min: null, exclude: null, unused: null, onFail: null}",
        "{onFail: {noMatureVersion: null, missingTime: null}}",
    ] {
        let dir = workspace(&[
            (
                "pnpm-workspace.yaml",
                concat!(
                    "include:\n  ./policy.yaml: '*'\nminimumReleaseAge: 1440\n",
                    "minimumReleaseAgeExclude: []\nminimumReleaseAgeExcludePrune: true\n",
                    "minimumReleaseAgeStrict: true\nminimumReleaseAgeIgnoreMissingTime: false\n",
                ),
            ),
            ("policy.yaml", &format!("agePolicy: {policy}\n")),
        ]);
        load(dir.path()).unwrap();
    }
}

#[test]
fn grouped_init_settings_cannot_override_another_owner() {
    for (key, value) in [
        ("initType", "{type: commonjs}"),
        ("initPackageManager", "{packageManager: false}"),
        ("initVersion", "{version: 2.0.0}"),
        ("initLicense", "{license: MIT}"),
        ("initAuthorName", "{author: {name: pnpm}}"),
        ("initAuthorEmail", "{author: {email: dev@pnpm.com}}"),
        ("initAuthorUrl", "{author: {url: https://pnpm.io}}"),
    ] {
        let dir = workspace(&[
            ("pnpm-workspace.yaml", &format!("include:\n  ./policy.yaml: '*'\n{key}: true\n")),
            ("policy.yaml", &format!("init: {value}\n")),
        ]);
        let error = load(dir.path()).unwrap_err();
        assert!(matches!(error, IncludeError::DuplicateSetting { .. }), "{error:?}");
    }
}

#[test]
fn null_init_fields_leave_flat_settings_to_their_owner() {
    for policy in [
        "null",
        "{type: null, packageManager: null, version: null, license: null, author: null}",
        "{author: {name: null, email: null, url: null}}",
    ] {
        let dir = workspace(&[
            (
                "pnpm-workspace.yaml",
                concat!(
                    "include:\n  ./policy.yaml: '*'\ninitType: module\n",
                    "initPackageManager: true\ninitVersion: 1.0.0\ninitLicense: ISC\n",
                    "initAuthorName: flat\ninitAuthorEmail: flat@example.com\n",
                    "initAuthorUrl: https://example.com\n",
                ),
            ),
            ("policy.yaml", &format!("init: {policy}\n")),
        ]);
        load(dir.path()).unwrap();
    }
}

#[test]
fn a_delegated_init_section_owns_the_fields_it_sets() {
    let dir = workspace(&[
        ("pnpm-workspace.yaml", "include:\n  ./policy.yaml: [init]\n"),
        ("policy.yaml", "init: {type: commonjs, author: {name: pnpm, email: dev@pnpm.com}}\n"),
    ]);
    let document = load(dir.path()).unwrap();
    for key in ["init", "initType", "initAuthorName", "initAuthorEmail"] {
        assert_eq!(local_owner(&document, &setting(key)).as_deref(), Some("./policy.yaml"));
    }
}

#[test]
fn grouped_fetch_settings_cannot_override_another_owner() {
    for (key, value) in [
        ("fetchRetries", "{retries: 2}"),
        ("fetchRetries", "{retries: {max: 2}}"),
        ("fetchRetryFactor", "{retries: {factor: 2}}"),
        ("fetchRetryMintimeout", "{retries: {minDelay: 1s}}"),
        ("fetchRetryMaxtimeout", "{retries: {maxDelay: 1s}}"),
        ("fetchTimeout", "{timeout: 1s}"),
        ("fetchWarnTimeoutMs", "{warn: {slowRequest: 1s}}"),
        ("fetchMinSpeedKiBps", "{warn: {slowDownload: 2}}"),
    ] {
        let dir = workspace(&[
            ("pnpm-workspace.yaml", &format!("include:\n  ./network.yaml: [fetch]\n{key}: 1\n")),
            ("network.yaml", &format!("fetch: {value}\n")),
        ]);
        let error = load(dir.path()).unwrap_err();
        assert!(matches!(error, IncludeError::DuplicateSetting { .. }), "{key}: {error:?}");
    }
}

#[test]
fn unset_fetch_fields_leave_flat_settings_to_their_owner() {
    for value in [
        "null",
        "{retries: null, timeout: null, warn: null}",
        "{retries: {max: null, factor: null, minDelay: null, maxDelay: null}}",
        "{warn: {slowRequest: null, slowDownload: null}}",
    ] {
        let dir = workspace(&[
            (
                "pnpm-workspace.yaml",
                concat!(
                    "include:\n  ./network.yaml: [fetch]\nfetchRetries: 1\n",
                    "fetchRetryFactor: 1\nfetchRetryMintimeout: 1\nfetchRetryMaxtimeout: 1\n",
                    "fetchTimeout: 1\nfetchWarnTimeoutMs: 1\nfetchMinSpeedKiBps: 1\n",
                ),
            ),
            ("network.yaml", &format!("fetch: {value}\n")),
        ]);
        load(dir.path()).unwrap();
    }
}

#[test]
fn grouped_trust_policy_cannot_override_another_owner() {
    for (key, value) in [
        ("trustPolicyExclude", "{exclude: [gone]}"),
        ("trustPolicyIgnoreAfter", "{ignoreAfter: 1d}"),
        ("trustPolicyExcludePrune", "{unused: prune}"),
    ] {
        let dir = workspace(&[
            (
                "pnpm-workspace.yaml",
                &format!("include:\n  ./policy.yaml: [trustPolicy]\n{key}: true\n"),
            ),
            ("policy.yaml", &format!("trustPolicy: {value}\n")),
        ]);
        assert!(matches!(load(dir.path()).unwrap_err(), IncludeError::DuplicateSetting { .. }));
    }
}

#[test]
fn a_config_dependency_delegated_trust_policy_owns_the_fields_it_sets() {
    let dir = policy_workspace(
        r#"{"name":"@acme/policy","pnpm":{"config":"./config.yaml"}}"#,
        &[(
            "config.yaml",
            "trustPolicy: {mode: no-downgrade, exclude: [example], ignoreAfter: 2w, unused: warn}\n",
        )],
    );
    let document = load(dir.path()).unwrap();
    for key in
        ["trustPolicy", "trustPolicyExclude", "trustPolicyIgnoreAfter", "trustPolicyExcludePrune"]
    {
        assert_eq!(local_owner(&document, &setting(key)).as_deref(), Some("@acme/policy"));
    }
}

#[test]
fn grouped_lockfile_settings_cannot_override_another_owner() {
    for (key, flat, value) in [
        ("lockfileDir", "lockfileDir: ./lock", "{dir: ./lock}"),
        (
            "lockfileIncludeTarballUrl",
            "lockfileIncludeTarballUrl: true",
            "{includeTarballUrl: true}",
        ),
        ("excludeLinksFromLockfile", "excludeLinksFromLockfile: true", "{excludeLinks: true}"),
        ("sharedWorkspaceLockfile", "sharedWorkspaceLockfile: false", "{shared: false}"),
        ("gitBranchLockfile", "gitBranchLockfile: true", "{perBranch: true}"),
        ("gitBranchLockfile", "gitBranchLockfile: true", "{perBranch: {enabled: true}}"),
        ("mergeGitBranchLockfiles", "mergeGitBranchLockfiles: true", "{perBranch: {merge: true}}"),
        (
            "mergeGitBranchLockfilesBranchPattern",
            "mergeGitBranchLockfilesBranchPattern: [main]",
            "{perBranch: {mergeOn: [main]}}",
        ),
    ] {
        let dir = workspace(&[
            ("pnpm-workspace.yaml", &format!("include:\n  ./lockfile.yaml: [lockfile]\n{flat}\n")),
            ("lockfile.yaml", &format!("lockfile: {value}\n")),
        ]);
        let error = load(dir.path()).unwrap_err();
        assert!(matches!(error, IncludeError::DuplicateSetting { .. }), "{key}: {error:?}");
    }
}

#[test]
fn unset_lockfile_fields_leave_flat_settings_to_their_owner() {
    for value in [
        "null",
        "{dir: null, includeTarballUrl: null, excludeLinks: null, shared: null, perBranch: null}",
        "{perBranch: {enabled: null, merge: null, mergeOn: null}}",
    ] {
        let dir = workspace(&[
            (
                "pnpm-workspace.yaml",
                concat!(
                    "include:\n  ./lockfile.yaml: [lockfile]\n",
                    "lockfileDir: ./lock\nlockfileIncludeTarballUrl: true\n",
                    "excludeLinksFromLockfile: true\nsharedWorkspaceLockfile: false\n",
                    "gitBranchLockfile: true\nmergeGitBranchLockfiles: true\n",
                    "mergeGitBranchLockfilesBranchPattern: [main]\n",
                ),
            ),
            ("lockfile.yaml", &format!("lockfile: {value}\n")),
        ]);
        load(dir.path()).unwrap();
    }
}

#[test]
fn lockfile_dir_in_a_fragment_is_rebased() {
    let dir = workspace(&[
        ("ws/pnpm-workspace.yaml", "include:\n  ../shared/lockfile.yaml: [lockfile]\n"),
        ("shared/lockfile.yaml", "lockfile: {dir: config/lock}\n"),
    ]);
    let expected: yaml_serde::Value =
        yaml_serde::from_str("lockfile:\n  dir: ../shared/config/lock\n").unwrap();
    assert_eq!(merged(&dir.path().join("ws")), expected);
}

#[test]
fn grouped_virtual_store_settings_cannot_override_another_owner() {
    for (key, value) in [
        ("virtualStoreType", "{type: global}"),
        ("enableGlobalVirtualStore", "{type: global}"),
        ("virtualStoreType", "global"),
        ("virtualStoreDir", "{dir: store}"),
        ("virtualStoreDirMaxLength", "{dirMaxLength: 50}"),
    ] {
        let dir = workspace(&[
            (
                "pnpm-workspace.yaml",
                &format!("include:\n  ./layout.yaml: [virtualStore]\n{key}: 1\n"),
            ),
            ("layout.yaml", &format!("virtualStore: {value}\n")),
        ]);
        let error = load(dir.path()).unwrap_err();
        assert!(matches!(error, IncludeError::DuplicateSetting { .. }), "{key}: {error:?}");
    }
}

#[test]
fn an_included_virtual_store_section_rebases_its_dir() {
    let dir = workspace(&[
        ("pnpm-workspace.yaml", "include:\n  ./config/layout.yaml: [virtualStore]\n"),
        ("config/layout.yaml", "virtualStore: {type: global, dir: .pnpm, dirMaxLength: 50}\n"),
    ]);
    let expected: yaml_serde::Value =
        yaml_serde::from_str("virtualStore: {type: global, dir: config/.pnpm, dirMaxLength: 50}")
            .unwrap();
    assert_eq!(merged(dir.path()), expected);
}

#[test]
fn a_config_dependency_cannot_set_the_virtual_store_dir() {
    let root = POLICY_ROOT.replace('[', "[virtualStore, ");
    let manifest_path = format!("{POLICY_DIR}/package.json");
    let config_path = format!("{POLICY_DIR}/config.yaml");
    let load_section = |section: &str| {
        let dir = workspace(&[
            ("pnpm-workspace.yaml", &root),
            (&manifest_path, r#"{"name":"@acme/policy","pnpm":{"config":"./config.yaml"}}"#),
            (&config_path, &format!("virtualStore: {section}\n")),
        ]);
        load(dir.path())
    };
    let error = load_section("{dir: store}").unwrap_err();
    assert!(
        matches!(&error, IncludeError::ForbiddenPackageSetting { setting, .. } if setting == "virtualStoreDir"),
        "{error:?}",
    );
    load_section("{type: global, dirMaxLength: 50}").unwrap();
}

#[test]
fn a_placeholder_field_of_a_section_claims_every_setting_it_could_name() {
    let dir = workspace(&[
        ("pnpm-workspace.yaml", "include:\n  ./layout.yaml: [virtualStore]\nvirtualStoreDir: a\n"),
        ("layout.yaml", "virtualStore:\n  ${FIELD}: b\n"),
    ]);
    let error = load(dir.path()).unwrap_err();
    assert!(matches!(error, IncludeError::DuplicateSetting { .. }), "{error:?}");
}

#[test]
fn a_null_placeholder_field_of_a_section_claims_nothing() {
    let dir = workspace(&[
        ("pnpm-workspace.yaml", "include:\n  ./layout.yaml: [virtualStore]\nvirtualStoreDir: a\n"),
        ("layout.yaml", "virtualStore:\n  ${FIELD}: null\n"),
    ]);
    load(dir.path()).unwrap();
}

#[test]
fn grouped_scripts_settings_cannot_override_another_owner() {
    for (key, value) in [
        ("workspaceConcurrency", "{concurrency: 2}"),
        ("requiredScripts", "{required: [build]}"),
        ("enablePrePostScripts", "{prePost: true}"),
        ("scriptShell", "{shell: bash}"),
        ("scriptShell", "{shell: null}"),
        ("shellEmulator", "{shellEmulator: true}"),
        ("nodeOptions", "{nodeOptions: null}"),
        ("verifyDepsBeforeRun", "{verifyDeps: warn}"),
    ] {
        let dir = workspace(&[
            ("pnpm-workspace.yaml", &format!("include:\n  ./tasks.yaml: [scripts]\n{key}: 1\n")),
            ("tasks.yaml", &format!("scripts: {value}\n")),
        ]);
        let error = load(dir.path()).unwrap_err();
        assert!(matches!(error, IncludeError::DuplicateSetting { .. }), "{key}: {error:?}");
    }
}

#[test]
fn a_null_scripts_field_that_clears_nothing_is_not_owned() {
    let dir = workspace(&[
        ("pnpm-workspace.yaml", "include:\n  ./tasks.yaml: [scripts]\nshellEmulator: true\n"),
        ("tasks.yaml", "scripts: {shellEmulator: null}\n"),
    ]);
    load(dir.path()).unwrap();
}

#[test]
fn an_included_scripts_section_rebases_a_path_like_shell() {
    for (shell, rebased) in [("./sh", "./config/sh"), ("bash", "bash")] {
        let dir = workspace(&[
            ("pnpm-workspace.yaml", "include:\n  ./config/tasks.yaml: [scripts]\n"),
            ("config/tasks.yaml", &format!("scripts: {{shell: {shell}}}\n")),
        ]);
        let expected: yaml_serde::Value =
            yaml_serde::from_str(&format!("scripts: {{shell: {rebased}}}")).unwrap();
        assert_eq!(merged(dir.path()), expected);
    }
}

#[test]
fn a_config_dependency_cannot_set_the_scripts_shell() {
    let root = POLICY_ROOT.replace('[', "[scripts, ");
    let manifest_path = format!("{POLICY_DIR}/package.json");
    let config_path = format!("{POLICY_DIR}/config.yaml");
    let load_section = |section: &str| {
        let dir = workspace(&[
            ("pnpm-workspace.yaml", &root),
            (&manifest_path, r#"{"name":"@acme/policy","pnpm":{"config":"./config.yaml"}}"#),
            (&config_path, &format!("scripts: {section}\n")),
        ]);
        load(dir.path())
    };
    let error = load_section("{shell: bash}").unwrap_err();
    assert!(
        matches!(&error, IncludeError::ForbiddenPackageSetting { setting, .. } if setting == "scriptShell"),
        "{error:?}",
    );
    load_section("{concurrency: 2, prePost: false}").unwrap();
}
