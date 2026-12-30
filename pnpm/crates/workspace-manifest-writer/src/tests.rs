//! Tests for the workspace-manifest catalog writer.
//!
//! Structural cases assert the parsed shape; the format-sensitive cases
//! assert byte-for-byte.

use std::{
    fs,
    path::PathBuf,
};
use tempfile::TempDir;

use indexmap::IndexMap;
use pnpm_catalogs_types::Catalogs;
use pnpm_package_manifest::PackageManifest;

use crate::{
    CatalogReferenceSources,
    UpdateWorkspaceManifestOptions,
    WORKSPACE_MANIFEST_FILENAME,
    update_workspace_manifest,
};

fn catalogs(entries: &[(&str, &[(&str, &str)])]) -> Catalogs {
    entries
        .iter()
        .map(|(name, deps)| {
            let map = deps
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            (name.to_string(), map)
        })
        .collect()
}

/// Run `update_workspace_manifest` against `original` (when `Some`) and return
/// the resulting file contents, or `None` when no file exists afterward.
fn run(original: Option<&str>, updated: &Catalogs) -> Option<String> {
    run_with(
        original,
        &UpdateWorkspaceManifestOptions { updated_catalogs: Some(updated), ..Default::default() },
    )
}

fn run_with(original: Option<&str>, opts: &UpdateWorkspaceManifestOptions<'_>) -> Option<String> {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    if let Some(text) = original {
        fs::write(&path, text).expect("seed manifest");
    }
    update_workspace_manifest(dir.path(), opts).expect("update succeeds");
    fs::read_to_string(&path).ok()
}

/// [`run_with`] for the cleanup cases: merge `updated` (when `Some`), then
/// run the `catalog.unused: prune` pass over `projects`.
fn run_cleanup(
    original: Option<&str>,
    updated: Option<&Catalogs>,
    projects: &[&PackageManifest],
) -> Option<String> {
    run_with(
        original,
        &UpdateWorkspaceManifestOptions {
            updated_catalogs: updated,
            catalog_prune: true,
            catalog_references: CatalogReferenceSources {
                all_projects: projects,
                ..Default::default()
            },
            ..Default::default()
        },
    )
}

fn project(manifest: serde_json::Value) -> PackageManifest {
    PackageManifest::from_value(PathBuf::from("project/package.json"), manifest)
}

/// Run `set_config_dependencies` with a single entry against `original`
/// (when `Some`) and return the resulting file contents.
fn run_config_dep(original: Option<&str>, name: &str, specifier: &str) -> String {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    if let Some(text) = original {
        fs::write(&path, text).expect("seed manifest");
    }
    crate::set_config_dependencies(dir.path(), [(name, specifier)]).expect("update succeeds");
    fs::read_to_string(&path).expect("file written")
}

/// Run `set_allow_builds` against `original` (when `Some`) and return the
/// resulting file contents (or `None` when no file exists afterward).
fn run_allow_builds(original: Option<&str>, entries: &[(&str, bool)]) -> Option<String> {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    if let Some(text) = original {
        fs::write(&path, text).expect("seed manifest");
    }
    crate::set_allow_builds(dir.path(), entries.iter().copied()).expect("update succeeds");
    fs::read_to_string(&path).ok()
}

/// Run `scaffold_allow_builds` against `original` (when `Some`) and
/// return the resulting file contents (or `None` when no file exists
/// afterward).
fn run_scaffold_allow_builds(original: Option<&str>, names: &[&str]) -> Option<String> {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    if let Some(text) = original {
        fs::write(&path, text).expect("seed manifest");
    }
    crate::scaffold_allow_builds(dir.path(), names.iter().copied()).expect("update succeeds");
    fs::read_to_string(&path).ok()
}

fn patched_deps(entries: &[(&str, &str)]) -> IndexMap<String, String> {
    entries
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

/// Run `set_patched_dependencies` against `original` (when `Some`) and return
/// the resulting file contents.
fn run_patched_deps(original: Option<&str>, entries: &[(&str, &str)]) -> String {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    if let Some(text) = original {
        fs::write(&path, text).expect("seed manifest");
    }
    crate::set_patched_dependencies(dir.path(), &patched_deps(entries)).expect("update succeeds");
    fs::read_to_string(&path).expect("file written")
}

fn run_patched_deps_path(original: Option<&str>, entries: &[(&str, &str)]) -> (TempDir, PathBuf) {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    if let Some(text) = original {
        fs::write(&path, text).expect("seed manifest");
    }
    crate::set_patched_dependencies(dir.path(), &patched_deps(entries)).expect("update succeeds");
    (dir, path)
}

fn overrides(entries: &[(&str, &str)]) -> IndexMap<String, String> {
    entries
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// Run `set_overrides` against `original` (when `Some`) and return the
/// resulting file contents, or `None` when no file exists afterward.
fn run_overrides(original: Option<&str>, entries: &IndexMap<String, String>) -> Option<String> {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    if let Some(text) = original {
        fs::write(&path, text).expect("seed manifest");
    }
    crate::set_overrides(
        dir.path(),
        entries
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str())),
    )
    .expect("set_overrides succeeds");
    fs::read_to_string(&path).ok()
}

/// Run `set_audit_ignore_ghsas` against `original` (when `Some`) and return
/// the resulting file contents, or `None` when no file exists afterward.
fn run_ignore_ghsas(original: Option<&str>, ghsas: &[&str]) -> Option<String> {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    if let Some(text) = original {
        fs::write(&path, text).expect("seed manifest");
    }
    let owned: Vec<String> = ghsas
        .iter()
        .map(ToString::to_string)
        .collect();
    crate::set_audit_ignore_ghsas(dir.path(), &owned).expect("set_audit_ignore_ghsas succeeds");
    fs::read_to_string(&path).ok()
}

/// Run `remove_overrides` against `original` and return the resulting file
/// contents, or `None` when no file exists afterward.
fn run_remove_overrides(original: Option<&str>, selectors: &[&str]) -> Option<String> {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    if let Some(text) = original {
        fs::write(&path, text).expect("seed manifest");
    }
    let selectors: Vec<String> = selectors
        .iter()
        .copied()
        .map(ToString::to_string)
        .collect();
    crate::remove_overrides(dir.path(), &selectors).expect("remove succeeds");
    fs::read_to_string(&path).ok()
}

fn run_permissions_clearing_legacy(
    original: Option<&str>,
    entries: &[(&str, bool)],
) -> Option<String> {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    if let Some(text) = original {
        fs::write(&path, text).expect("seed manifest");
    }
    crate::set_permissions(
        dir.path(),
        entries
            .iter()
            .map(|&(name, allowed)| (name, crate::PermissionValue::Build(allowed))),
    )
    .expect("update succeeds");
    fs::read_to_string(&path).ok()
}

/// Run `set_minimum_release_age_excludes` against `original` and return the
/// resulting file contents, or `None` when no file exists afterward.
fn run_age_excludes(original: Option<&str>, excludes: &[&str]) -> Option<String> {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    if let Some(text) = original {
        fs::write(&path, text).expect("seed manifest");
    }
    let owned: Vec<String> = excludes
        .iter()
        .map(ToString::to_string)
        .collect();
    crate::set_minimum_release_age_excludes(dir.path(), &owned)
        .expect("set_minimum_release_age_excludes succeeds");
    fs::read_to_string(&path).ok()
}

// --- generic top-level field set/delete (pnpm config set / delete) ---

fn run_update_field(
    original: Option<&str>,
    key: &str,
    value: &serde_json::Value,
) -> Option<String> {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    if let Some(text) = original {
        fs::write(&path, text).expect("seed manifest");
    }
    crate::update_manifest_field(&path, key, value).expect("update succeeds");
    fs::read_to_string(&path).ok()
}

/// Ported from upstream `removeCatalogs.test.ts`. The upstream tests
/// assert the parsed shape; these assert the format-preserving text the
/// pacquet writer produces for the same inputs.
mod remove_unused_catalogs {
    use super::{
        catalogs,
        project,
        run_cleanup,
        run_with,
    };
    use crate::{
        CatalogReferenceSources,
        UpdateWorkspaceManifestOptions,
    };
    use pnpm_package_manifest::PackageManifest;

    #[test]
    fn empties_the_default_catalog_when_nothing_references_it() {
        let consumer = project(serde_json::json!({ "dependencies": { "foo": "^0.1.2" } }));
        let out = run_cleanup(
            Some("catalog:\n  unused: prune\n  entries:\n    foo: ^0.1.2\n"),
            None,
            &[&consumer],
        );
        assert_eq!(out.as_deref(), Some("catalog:\n  unused: prune\n  entries: {}\n"));
    }

    #[test]
    fn removes_the_unused_default_catalog_entries() {
        let consumer = project(serde_json::json!({
            "dependencies": { "foo": "^0.1.2", "bar": "catalog:" },
        }));
        let out = run_cleanup(
            Some("catalog:\n  unused: prune\n  entries:\n    bar: 3.2.1\n    foo: ^0.1.2\n"),
            None,
            &[&consumer],
        );
        assert_eq!(out.as_deref(), Some("catalog:\n  unused: prune\n  entries:\n    bar: 3.2.1\n"));
    }

    #[test]
    fn a_catalog_without_the_prune_policy_keeps_its_unused_entries() {
        let consumer = project(serde_json::json!({ "dependencies": { "def": "3.2.1" } }));
        for original in [
            "catalog:\n  foo: ^0.1.2\ncatalogs:\n  bar:\n    def: 3.2.1\n",
            "catalog:\n  unused: ignore\n  entries:\n    foo: ^0.1.2\n\
             catalogs:\n  bar:\n    unused: ignore\n    entries:\n      def: 3.2.1\n",
        ] {
            assert_eq!(run_cleanup(Some(original), None, &[&consumer]).as_deref(), Some(original));
        }
    }

    #[test]
    fn keeps_default_catalog_entries_referenced_as_catalog_default() {
        let consumer = project(serde_json::json!({
            "dependencies": { "react": "catalog:default", "bar": "catalog:" },
        }));
        let original = concat!(
            "catalog:\n  unused: prune\n  entries:\n    bar: 3.2.1\n    foo: 1.0.0\n    react: ^18.2.0\n",
            "overrides:\n  foo: catalog:default\n",
        );
        let out = run_cleanup(Some(original), None, &[&consumer]);
        assert_eq!(out.as_deref(), Some(original));
    }

    #[test]
    fn keeps_catalog_entries_referenced_with_whitespace_around_the_catalog_name() {
        let consumer = project(serde_json::json!({
            "dependencies": {
                "bar": "catalog: ",
                "react": "catalog: default",
                "foo": "catalog: legacy ",
            },
        }));
        let original = concat!(
            "catalog:\n  unused: prune\n  entries:\n    bar: 3.2.1\n    react: ^18.2.0\n",
            "catalogs:\n  legacy:\n    unused: prune\n    entries:\n      foo: 1.0.0\n",
        );
        let out = run_cleanup(Some(original), None, &[&consumer]);
        assert_eq!(out.as_deref(), Some(original));
    }

    #[test]
    fn removes_the_unused_entries_under_catalogs_default() {
        let consumer = project(serde_json::json!({
            "dependencies": { "foo": "^0.1.2", "bar": "catalog:" },
        }));
        let out = run_cleanup(
            Some(
                "catalogs:\n  default:\n    unused: prune\n    entries:\n      bar: 3.2.1\n      foo: ^0.1.2\n",
            ),
            None,
            &[&consumer],
        );
        assert_eq!(
            out.as_deref(),
            Some("catalogs:\n  default:\n    unused: prune\n    entries:\n      bar: 3.2.1\n"),
        );
    }

    #[test]
    fn empties_an_unused_named_catalog_and_keeps_the_others() {
        let consumer = project(serde_json::json!({ "dependencies": { "abc": "0.1.2" } }));
        let out = run_cleanup(
            Some(
                "catalogs:\n  foo:\n    unused: prune\n    entries:\n      abc: 0.1.2\n  bar:\n    def: 3.2.1\n",
            ),
            None,
            &[&consumer],
        );
        assert_eq!(
            out.as_deref(),
            Some("catalogs:\n  foo:\n    unused: prune\n    entries: {}\n  bar:\n    def: 3.2.1\n"),
        );
    }

    /// The same package name may be referenced per catalog; each referenced
    /// entry survives.
    #[test]
    fn keeps_the_same_package_in_each_referenced_catalog() {
        let consumer = project(serde_json::json!({
            "dependencies": { "def": "catalog:bar", "ghi": "catalog:foo", "abc": "catalog:foo" },
            "optionalDependencies": { "abc": "catalog:bar" },
        }));
        let original = concat!(
            "catalogs:\n",
            "  foo:\n    unused: prune\n    entries:\n      abc: 0.1.2\n      ghi: 7.8.9\n",
            "  bar:\n    unused: prune\n    entries:\n      abc: 1.2.3\n      def: 3.2.1\n",
        );
        let out = run_cleanup(Some(original), None, &[&consumer]);
        assert_eq!(out.as_deref(), Some(original));
    }

    /// One write both merges updated entries and drops the unreferenced ones.
    #[test]
    fn updates_catalogs_and_cleans_up_in_one_write() {
        let consumer = project(serde_json::json!({
            "dependencies": { "def": "catalog:bar", "ghi": "catalog:foo" },
        }));
        let out = run_cleanup(
            Some(concat!(
                "catalogs:\n",
                "  foo:\n    unused: prune\n    entries:\n      abc: 0.1.2\n      ghi: 7.8.9\n",
                "  bar:\n    def: 3.2.1\n",
            )),
            Some(&catalogs(&[("foo", &[("ghi", "7.9.9")])])),
            &[&consumer],
        );
        assert_eq!(
            out.as_deref(),
            Some(concat!(
                "catalogs:\n",
                "  foo:\n    unused: prune\n    entries:\n      ghi: 7.9.9\n",
                "  bar:\n    def: 3.2.1\n",
            )),
        );
    }

    #[test]
    fn skips_cleanup_without_projects() {
        let projects: [&PackageManifest; 0] = [];
        let out = run_cleanup(
            Some(
                "catalogs:\n  foo:\n    unused: prune\n    entries:\n      abc: 0.1.2\n      ghi: 7.8.9\n",
            ),
            Some(&catalogs(&[("foo", &[("ghi", "7.9.9")])])),
            &projects,
        );
        assert_eq!(
            out.as_deref(),
            Some(
                "catalogs:\n  foo:\n    unused: prune\n    entries:\n      abc: 0.1.2\n      ghi: 7.9.9\n"
            ),
        );
    }

    #[test]
    fn empties_a_flow_style_named_catalog() {
        let consumer = project(serde_json::json!({ "dependencies": { "def": "catalog:bar" } }));
        let original =
            "catalogs: { foo: { unused: prune, entries: { abc: 0.1.2 } }, bar: { def: 3.2.1 } }\n";
        let out = run_cleanup(Some(original), None, &[&consumer]);
        let parsed: serde_json::Value =
            serde_saphyr::from_str(out.as_deref().expect("file kept")).expect("valid yaml");
        assert_eq!(
            parsed["catalogs"],
            serde_json::json!({
                "foo": { "unused": "prune", "entries": {} },
                "bar": { "def": "3.2.1" },
            }),
        );
    }

    #[test]
    fn prunes_the_entries_of_a_flow_style_named_catalog() {
        let consumer = project(serde_json::json!({ "dependencies": { "abc": "catalog:foo" } }));
        let original =
            "catalogs: { foo: { unused: prune, entries: { abc: 0.1.2, ghi: 7.8.9 } } }\n";
        let out = run_cleanup(Some(original), None, &[&consumer]);
        assert_eq!(
            out.as_deref(),
            Some("catalogs: { foo: { unused: prune, entries: { abc: 0.1.2 } } }\n"),
        );
    }

    #[test]
    fn keeps_entries_referenced_only_by_workspace_overrides() {
        let consumer = project(serde_json::json!({ "dependencies": { "zoo": "^1.0.0" } }));
        let original = "catalog:\n  unused: prune\n  entries:\n    foo: 1.0.0\n\
            catalogs:\n  bar:\n    unused: prune\n    entries:\n      '@scope/def': 2.0.0\n\
            overrides:\n  foo: 'catalog:'\n  '@scope/parent@1>@scope/def': 'catalog:bar'\n";
        let out = run_cleanup(Some(original), None, &[&consumer]);
        assert_eq!(out.as_deref(), Some(original));
    }

    #[test]
    fn keeps_entries_a_wildcard_catalog_override_matches() {
        let consumer = project(serde_json::json!({ "dependencies": { "zoo": "^1.0.0" } }));
        let out = run_cleanup(
            Some(
                "catalog:\n  unused: prune\n  entries:\n    is-odd: 1.0.0\n    is-even: 1.0.0\n    not-used: 1.0.0\n\
                 catalogs:\n  scope:\n    unused: prune\n    entries:\n      '@scope/a': 2.0.0\n      '@other/b': 3.0.0\n\
                 overrides:\n  'is-*': 'catalog:'\n  'parent>@scope/*': 'catalog:scope'\n",
            ),
            None,
            &[&consumer],
        );
        assert_eq!(
            out.as_deref(),
            Some(
                "catalog:\n  unused: prune\n  entries:\n    is-odd: 1.0.0\n    is-even: 1.0.0\n\
                 catalogs:\n  scope:\n    unused: prune\n    entries:\n      '@scope/a': 2.0.0\n\
                 overrides:\n  'is-*': 'catalog:'\n  'parent>@scope/*': 'catalog:scope'\n",
            ),
        );
    }

    #[test]
    fn removes_entries_unreferenced_by_dependencies_and_overrides() {
        let consumer = project(serde_json::json!({ "dependencies": { "zoo": "^1.0.0" } }));
        let out = run_cleanup(
            Some(
                "catalog:\n  unused: prune\n  entries:\n    foo: 1.0.0\n    unusedDefault: 2.0.0\n\
                 catalogs:\n  bar:\n    unused: prune\n    entries:\n      def: 2.0.0\n      unusedNamed: 3.0.0\n\
                 overrides:\n  foo: 'catalog:'\n  def: 'catalog:bar'\n",
            ),
            None,
            &[&consumer],
        );
        assert_eq!(
            out.as_deref(),
            Some(
                "catalog:\n  unused: prune\n  entries:\n    foo: 1.0.0\n\
                 catalogs:\n  bar:\n    unused: prune\n    entries:\n      def: 2.0.0\n\
                 overrides:\n  foo: 'catalog:'\n  def: 'catalog:bar'\n",
            ),
        );
    }

    #[test]
    fn prune_preserves_leading_comments_of_kept_catalog_entries() {
        let consumer = project(serde_json::json!({
            "dependencies": { "is-number": "catalog:", "named": "catalog:shared" }
        }));
        let original = concat!(
            "catalog:\n",
            "  unused: prune\n",
            "  entries:\n",
            "    # Drop this comment with is-odd.\n",
            "    is-odd: 3.0.1\n",
            "    # Keep this comment with is-number.\n",
            "    is-number: 7.0.0\n",
            "catalogs:\n",
            "  shared:\n",
            "    unused: prune\n",
            "    entries:\n",
            "      unused: 1.0.0\n",
            "      # Keep this comment with named.\n",
            "      named: 1.0.0\n",
        );
        let expected = concat!(
            "catalog:\n",
            "  unused: prune\n",
            "  entries:\n",
            "    # Keep this comment with is-number.\n",
            "    is-number: 7.0.0\n",
            "catalogs:\n",
            "  shared:\n",
            "    unused: prune\n",
            "    entries:\n",
            "      # Keep this comment with named.\n",
            "      named: 1.0.0\n",
        );
        let out = run_cleanup(Some(original), None, &[&consumer]);
        eprintln!("{}", out.as_deref().unwrap_or("<none>"));
        assert_eq!(out.as_deref(), Some(expected));
    }

    #[test]
    fn prune_preserves_comments_on_the_next_catalog() {
        let consumer = project(serde_json::json!({
            "dependencies": { "foo": "catalog:first", "bar": "catalog:second" }
        }));
        let original = concat!(
            "catalogs:\n",
            "  first:\n",
            "    unused: prune\n",
            "    entries:\n",
            "      foo: 1.0.0\n",
            "      unused: 2.0.0\n",
            "  # Keep this comment with second.\n",
            "  second:\n",
            "    bar: 3.0.0\n",
        );
        let expected = original.replace("      unused: 2.0.0\n", "");
        let out = run_cleanup(Some(original), None, &[&consumer]);
        eprintln!("{}", out.as_deref().unwrap_or("<none>"));
        assert_eq!(out.as_deref(), Some(expected.as_str()));
    }

    #[test]
    fn prune_preserves_detached_and_mixed_indent_comments_after_removed_entry() {
        let consumer = project(serde_json::json!({
            "dependencies": { "second": "catalog:", "third": "catalog:" }
        }));
        let original = concat!(
            "catalog:\n",
            "  unused: prune\n",
            "  entries:\n",
            "    first: 1.0.0\n",
            "    # Keep comment separated by a blank line.\n",
            "\n",
            "    second: 2.0.0\n",
            "    unused: 3.0.0\n",
            "# Top-level section note.\n",
            "    # Keep comment below mixed indent.\n",
            "    third: 4.0.0\n",
        );
        let expected = concat!(
            "catalog:\n",
            "  unused: prune\n",
            "  entries:\n",
            "    # Keep comment separated by a blank line.\n",
            "\n",
            "    second: 2.0.0\n",
            "# Top-level section note.\n",
            "    # Keep comment below mixed indent.\n",
            "    third: 4.0.0\n",
        );
        let out = run_cleanup(Some(original), None, &[&consumer]);
        eprintln!("{}", out.as_deref().unwrap_or("<none>"));
        assert_eq!(out.as_deref(), Some(expected));
    }

    #[test]
    fn prune_keeps_one_blank_line_between_blank_separated_entries() {
        let consumer = project(serde_json::json!({
            "dependencies": { "kept": "catalog:", "named": "catalog:shared" }
        }));
        let original = concat!(
            "catalog:\n",
            "  unused: prune\n",
            "  entries:\n",
            "    first: 1.0.0\n",
            "\n",
            "    kept: 2.0.0\n",
            "\n",
            "    middle: 3.0.0\n",
            "\n",
            "    last: 4.0.0\n",
            "\n",
            "catalogs:\n",
            "  shared:\n",
            "    unused: prune\n",
            "    entries:\n",
            "      named: 1.0.0\n",
            "\n",
            "      unused: 2.0.0\n",
        );
        let expected = concat!(
            "catalog:\n",
            "  unused: prune\n",
            "  entries:\n",
            "    kept: 2.0.0\n",
            "\n",
            "catalogs:\n",
            "  shared:\n",
            "    unused: prune\n",
            "    entries:\n",
            "      named: 1.0.0\n",
        );
        let out = run_cleanup(Some(original), None, &[&consumer]);
        eprintln!("{}", out.as_deref().unwrap_or("<none>"));
        assert_eq!(out.as_deref(), Some(expected));
    }

    #[test]
    fn an_aliased_named_catalog_is_neither_written_nor_pruned() {
        let original = "catalogs:\n  first: &shared\n    unused: prune\n    entries:\n      abc: 0.1.2\n  second: *shared\n";
        let dir = tempfile::TempDir::new().expect("temp dir");
        let path = dir.path().join(crate::WORKSPACE_MANIFEST_FILENAME);
        std::fs::write(&path, original).expect("seed manifest");
        let updated = catalogs(&[("second", &[("ghi", "1.0.0")])]);
        let error = crate::update_workspace_manifest(
            dir.path(),
            &UpdateWorkspaceManifestOptions {
                updated_catalogs: Some(&updated),
                ..Default::default()
            },
        )
        .expect_err("an aliased catalog cannot be edited in place");
        assert!(matches!(
            error,
            crate::UpdateWorkspaceManifestError::UnsupportedInlineBlock { .. }
        ));
        assert_eq!(std::fs::read_to_string(&path).expect("read manifest"), original);

        let consumer = project(serde_json::json!({ "dependencies": { "abc": "catalog:first" } }));
        assert_eq!(run_cleanup(Some(original), None, &[&consumer]).as_deref(), Some(original));
    }

    #[test]
    fn prune_of_the_last_entry_drops_the_trailing_blank_line() {
        let consumer = project(serde_json::json!({ "dependencies": { "kept": "catalog:" } }));
        let original =
            "catalog:\n  unused: prune\n  entries:\n    kept: 1.0.0\n    unused: 2.0.0\n\n";
        let out = run_cleanup(Some(original), None, &[&consumer]);
        eprintln!("{}", out.as_deref().unwrap_or("<none>"));
        assert_eq!(
            out.as_deref(),
            Some("catalog:\n  unused: prune\n  entries:\n    kept: 1.0.0\n"),
        );
    }

    #[test]
    fn removing_an_entry_keeps_whitespace_below_it_out_of_the_scalar_above() {
        for body in ["    link:../keep\n", "    example: |+\n      text\n"] {
            let original =
                format!("overrides:\n  keep: |-\n{body}  drop: 1.0.0\n      \n  other: 2.0.0\n");
            let before: serde_json::Value = serde_saphyr::from_str(&original).expect("valid yaml");
            let out = super::run_remove_overrides(Some(&original), &["drop"]).expect("file kept");
            eprintln!("{out}");
            let parsed: serde_json::Value = serde_saphyr::from_str(&out).expect("valid yaml");
            assert_eq!(parsed["overrides"]["keep"], before["overrides"]["keep"]);
            assert_eq!(out, format!("overrides:\n  keep: |-\n{body}  other: 2.0.0\n"));
        }
    }

    #[test]
    fn removing_an_entry_takes_its_non_breaking_space_continuation_line() {
        let original = concat!(
            "overrides:\n",
            "  keep: |+\n",
            "    link:../keep\n",
            "  drop: link:../drop\n",
            "    \u{00a0}\n",
            "  other: 2.0.0\n",
        );
        let before: serde_json::Value = serde_saphyr::from_str(original).expect("valid yaml");
        let out = super::run_remove_overrides(Some(original), &["drop"]).expect("file kept");
        eprintln!("{out}");
        let parsed: serde_json::Value = serde_saphyr::from_str(&out).expect("valid yaml");
        assert_eq!(parsed["overrides"]["keep"], before["overrides"]["keep"]);
        assert_eq!(out, "overrides:\n  keep: |+\n    link:../keep\n  other: 2.0.0\n");
    }

    #[test]
    fn removing_an_entry_keeps_a_key_that_starts_with_a_non_breaking_space() {
        let original = "overrides:\n  foo: 1.0.0\n  other: 3.0.0\n  \u{00a0}foo: 2.0.0\n";
        let out = super::run_remove_overrides(Some(original), &["foo"]).expect("file kept");
        eprintln!("{out}");
        assert_eq!(out, "overrides:\n  other: 3.0.0\n  \u{00a0}foo: 2.0.0\n");
    }

    #[test]
    fn prune_of_the_last_entry_keeps_a_non_breaking_space_line_above_it() {
        let consumer = project(serde_json::json!({ "dependencies": { "kept": "catalog:" } }));
        let original = "catalog:\n  unused: prune\n  entries:\n    kept: first\n      \u{00a0}\n    unused: 2.0.0\n\n";
        let before: serde_json::Value = serde_saphyr::from_str(original).expect("valid yaml");
        let out = run_cleanup(Some(original), None, &[&consumer]).expect("file kept");
        eprintln!("{out}");
        let parsed: serde_json::Value = serde_saphyr::from_str(&out).expect("valid yaml");
        assert_eq!(parsed["catalog"]["entries"]["kept"], before["catalog"]["entries"]["kept"]);
        assert_eq!(out, "catalog:\n  unused: prune\n  entries:\n    kept: first\n      \u{00a0}\n");
    }

    #[test]
    fn removing_the_last_entry_keeps_whitespace_content_of_the_scalar_above() {
        let original = concat!(
            "overrides:\n",
            "  keep: |-\n",
            "    link:../keep\n",
            "      \n",
            "  drop: 1.0.0\n",
        );
        let out = super::run_remove_overrides(Some(original), &["drop"]).expect("file kept");
        eprintln!("{out}");
        let parsed: serde_json::Value = serde_saphyr::from_str(&out).expect("valid yaml");
        assert_eq!(parsed["overrides"]["keep"], "link:../keep\n  ");
        assert_eq!(out, "overrides:\n  keep: |-\n    link:../keep\n      \n");
    }

    #[test]
    fn removing_block_scalar_entry_drops_hash_lines_inside_scalar_and_preserves_sibling_comment() {
        let original = concat!(
            "overrides:\n",
            "  keep: |-\n",
            "    link:../keep\n",
            "  drop: |-\n",
            "    link:../old\n",
            "    #suffix\n",
            "  # Keep this comment with stay.\n",
            "  stay: 1.0.0\n",
        );
        let out = super::run_remove_overrides(Some(original), &["drop"]).expect("file kept");
        eprintln!("{out}");
        let parsed: serde_json::Value = serde_saphyr::from_str(&out).expect("valid yaml");
        let overrides = &parsed["overrides"];
        assert_eq!(overrides["keep"], "link:../keep");
        assert_eq!(overrides["stay"], "1.0.0");
        assert!(overrides.get("drop").is_none());
        assert_eq!(
            out,
            concat!(
                "overrides:\n",
                "  keep: |-\n",
                "    link:../keep\n",
                "  # Keep this comment with stay.\n",
                "  stay: 1.0.0\n",
            ),
        );

        let trailing_original = concat!(
            "overrides:\n",
            "  keep: |-\n",
            "    link:../keep\n",
            "  drop: |-\n",
            "    link:../old\n",
            "    #suffix\n",
        );
        let trailing_out =
            super::run_remove_overrides(Some(trailing_original), &["drop"]).expect("file kept");
        eprintln!("{trailing_out}");
        let trailing_parsed: serde_json::Value =
            serde_saphyr::from_str(&trailing_out).expect("valid yaml");
        let trailing_overrides = &trailing_parsed["overrides"];
        assert_eq!(trailing_overrides["keep"], "link:../keep");
        assert!(trailing_overrides.get("drop").is_none());
        assert_eq!(trailing_out, "overrides:\n  keep: |-\n    link:../keep\n");
    }

    #[test]
    fn removing_entry_after_block_scalar_preserves_kept_scalar_value() {
        let with_nested_comment = concat!(
            "overrides:\n",
            "  keep: |-\n",
            "    link:../keep\n",
            "  drop: 1.0.0\n",
            "    # nested note\n",
            "  stay: 2.0.0\n",
        );
        let out =
            super::run_remove_overrides(Some(with_nested_comment), &["drop"]).expect("file kept");
        eprintln!("{out}");
        let parsed: serde_json::Value = serde_saphyr::from_str(&out).expect("valid yaml");
        let overrides = &parsed["overrides"];
        assert_eq!(overrides["keep"], "link:../keep");
        assert_eq!(overrides["stay"], "2.0.0");
        assert!(overrides.get("drop").is_none());

        let with_kept_blank = concat!(
            "overrides:\n",
            "  keep: |+\n",
            "    link:../keep\n",
            "  drop: 1.0.0\n",
            "\n",
            "  stay: 2.0.0\n",
        );
        let blank_out =
            super::run_remove_overrides(Some(with_kept_blank), &["drop"]).expect("file kept");
        eprintln!("{blank_out}");
        let blank_parsed: serde_json::Value =
            serde_saphyr::from_str(&blank_out).expect("valid yaml");
        let blank_overrides = &blank_parsed["overrides"];
        assert_eq!(blank_overrides["keep"], "link:../keep\n");
        assert_eq!(blank_overrides["stay"], "2.0.0");
        assert!(blank_overrides.get("drop").is_none());

        let with_comment = concat!(
            "overrides:\n",
            "  keep: |+\n",
            "    link:../keep\n",
            "   # Section note.\n",
            "  drop: 1.0.0\n",
            "\n",
            "  stay: 2.0.0\n",
        );
        let comment_out =
            super::run_remove_overrides(Some(with_comment), &["drop"]).expect("file kept");
        eprintln!("{comment_out}");
        assert_eq!(
            comment_out,
            concat!(
                "overrides:\n",
                "  keep: |+\n",
                "    link:../keep\n",
                "   # Section note.\n",
                "\n",
                "  stay: 2.0.0\n",
            ),
        );
    }

    #[test]
    fn removing_block_scalar_entry_drops_over_indented_whitespace_content_line() {
        let original = concat!(
            "overrides:\n",
            "  keep: |-\n",
            "    link:../keep\n",
            "  drop: |-\n",
            "    link:../drop\n",
            "      \n",
            "  stay: 2.0.0\n",
        );
        let out = super::run_remove_overrides(Some(original), &["drop"]).expect("file kept");
        eprintln!("{out}");
        let parsed: serde_json::Value = serde_saphyr::from_str(&out).expect("valid yaml");
        let overrides = &parsed["overrides"];
        assert_eq!(overrides["keep"], "link:../keep");
        assert_eq!(overrides["stay"], "2.0.0");
        assert!(overrides.get("drop").is_none());
    }

    #[test]
    fn keeps_unreferenced_entries_listed_in_kept_catalogs() {
        let consumer = project(serde_json::json!({ "dependencies": { "abc": "catalog:foo" } }));
        let kept = catalogs(&[("default", &[("bar", "3.2.1")]), ("foo", &[("ghi", "7.8.9")])]);
        let out = run_with(
            Some(
                "catalog:\n  unused: prune\n  entries:\n    bar: 3.2.1\n    baz: 1.0.0\n\
                 catalogs:\n  foo:\n    unused: prune\n    entries:\n      abc: 0.1.2\n      ghi: 7.8.9\n      jkl: 1.0.0\n",
            ),
            &UpdateWorkspaceManifestOptions {
                catalog_prune: true,
                catalog_references: CatalogReferenceSources {
                    all_projects: &[&consumer],
                    kept_catalogs: Some(&kept),
                },
                ..Default::default()
            },
        );
        assert_eq!(
            out.as_deref(),
            Some(
                "catalog:\n  unused: prune\n  entries:\n    bar: 3.2.1\n\
                 catalogs:\n  foo:\n    unused: prune\n    entries:\n      abc: 0.1.2\n      ghi: 7.8.9\n",
            ),
        );
    }
}

/// The `minimumReleaseAgeExcludePrune` pass: entries of
/// `minimumReleaseAgeExclude` are pruned against the versions the
/// freshly resolved lockfile records.
mod minimum_release_age_exclude_prune {
    use super::run_with;
    use crate::{
        ResolvedPackageVersions,
        UpdateWorkspaceManifestOptions,
    };

    fn resolved(entries: &[(&str, &[&str])]) -> ResolvedPackageVersions {
        entries
            .iter()
            .map(|(name, versions)| {
                (
                    name.to_string(),
                    versions
                        .iter()
                        .map(ToString::to_string)
                        .collect(),
                )
            })
            .collect()
    }

    fn run_age_cleanup(
        original: Option<&str>,
        resolved: Option<&ResolvedPackageVersions>,
    ) -> Option<String> {
        run_with(
            original,
            &UpdateWorkspaceManifestOptions {
                prune_minimum_release_age_excludes: resolved,
                ..Default::default()
            },
        )
    }

    #[test]
    fn grouped_age_exclusions_preserve_comments_and_siblings() {
        let original =
            "agePolicy:\n  min: 7d\n  exclude:\n    - gone\n    - kept # reason\n  unused: prune\n";
        let out = run_age_cleanup(Some(original), Some(&resolved(&[("kept", &["1.0.0"])])));
        assert_eq!(out.unwrap(), original.replace("    - gone\n", ""));
    }

    #[test]
    fn grouped_age_exclusions_allow_indentless_sequences() {
        let original =
            "agePolicy:\n  min: 7d\n  exclude:\n  - gone\n  - kept # reason\n  unused: prune\n";
        let out = run_age_cleanup(Some(original), Some(&resolved(&[("kept", &["1.0.0"])])));
        assert_eq!(out.unwrap(), original.replace("  - gone\n", ""));
    }

    #[test]
    fn pruning_last_grouped_exclusion_does_not_restore_shadowed_entries() {
        let original =
            "minimumReleaseAgeExclude: [old]\nagePolicy:\n  min: 7d\n  exclude: [gone]\n";
        let out = run_age_cleanup(Some(original), Some(&resolved(&[])));
        assert_eq!(out.unwrap(), original.replace("[gone]", "[]"));
    }

    #[test]
    fn pruning_an_inline_group_leaves_the_minimum() {
        let original = "agePolicy: {min: 7d, exclude: [gone]}\n";
        let out = run_age_cleanup(Some(original), Some(&resolved(&[])));
        assert_eq!(out.unwrap(), original.replace("[gone]", "[]"));
    }

    #[test]
    fn additions_use_the_grouped_age_policy() {
        let out = run_with(
            Some("agePolicy:\n  min: 7d\n"),
            &UpdateWorkspaceManifestOptions {
                added_minimum_release_age_excludes: &["example@1.0.0".to_owned()],
                ..Default::default()
            },
        );
        let text = out.unwrap();
        assert!(text.contains("  exclude:\n    - example@1.0.0"), "{text}");
    }

    #[test]
    fn drops_a_versioned_entry_whose_version_is_no_longer_resolved() {
        let original = "packages:\n  - '*'\nminimumReleaseAgeExclude:\n  - foo@1.0.0\n";
        let out = run_age_cleanup(Some(original), Some(&resolved(&[("foo", &["2.0.0"])])));
        assert_eq!(out.as_deref(), Some("packages:\n  - '*'\n"));
    }

    #[test]
    fn keeps_a_versioned_entry_whose_version_is_resolved() {
        let original = "minimumReleaseAgeExclude:\n  - foo@1.0.0\n";
        let out = run_age_cleanup(Some(original), Some(&resolved(&[("foo", &["1.0.0"])])));
        assert_eq!(out.as_deref(), Some(original));
    }

    #[test]
    fn rewrites_a_narrowed_version_union_canonically() {
        let original = "minimumReleaseAgeExclude:\n  - foo@1.0.0 || 2.0.0\n";
        let out = run_age_cleanup(Some(original), Some(&resolved(&[("foo", &["2.0.0"])])));
        assert_eq!(out.as_deref(), Some("minimumReleaseAgeExclude:\n  - foo@2.0.0\n"));
    }

    #[test]
    fn rewrites_a_narrowed_version_union_with_double_quotes_when_workspace_manifest_uses_double_quotes()
     {
        let original = "trustPolicy: \"no-downgrade\"\nminimumReleaseAgeExclude:\n  - \"@scope/foo@1.0.0 || 2.0.0\"\n";
        let out = run_age_cleanup(Some(original), Some(&resolved(&[("@scope/foo", &["2.0.0"])])));
        assert_eq!(
            out.as_deref(),
            Some(
                "trustPolicy: \"no-downgrade\"\nminimumReleaseAgeExclude:\n  - \"@scope/foo@2.0.0\"\n",
            ),
        );
    }

    #[test]
    fn keeps_a_union_entry_verbatim_when_every_version_is_resolved() {
        let original = "minimumReleaseAgeExclude:\n  - foo@2.0.0 || 1.0.0\n";
        let out = run_age_cleanup(Some(original), Some(&resolved(&[("foo", &["1.0.0", "2.0.0"])])));
        assert_eq!(out.as_deref(), Some(original), "no version was dropped, so no rewrite");
    }

    #[test]
    fn keeps_a_bare_name_when_the_package_is_resolved() {
        let original = "minimumReleaseAgeExclude:\n  - foo\n";
        let out = run_age_cleanup(Some(original), Some(&resolved(&[("foo", &["2.0.0"])])));
        assert_eq!(out.as_deref(), Some(original));
    }

    /// A package resolved only via a non-semver source (git, tarball,
    /// `file:`) registers with an empty version set: its bare-name entry
    /// survives (the package is still a dependency) but its versioned
    /// entries are pruned (no exact version can be confirmed).
    #[test]
    fn keeps_the_bare_name_but_prunes_versions_of_a_non_semver_only_package() {
        let original = "minimumReleaseAgeExclude:\n  - foo\n  - foo@1.0.0\n";
        let out = run_age_cleanup(Some(original), Some(&resolved(&[("foo", &[])])));
        assert_eq!(out.as_deref(), Some("minimumReleaseAgeExclude:\n  - foo\n"));
    }

    #[test]
    fn drops_a_bare_name_when_the_package_is_absent() {
        let original = "minimumReleaseAgeExclude:\n  - foo\n  - bar@1.0.0\n";
        let out = run_age_cleanup(Some(original), Some(&resolved(&[("bar", &["1.0.0"])])));
        assert_eq!(out.as_deref(), Some("minimumReleaseAgeExclude:\n  - bar@1.0.0\n"));
    }

    #[test]
    fn keeps_a_glob_entry_with_no_match() {
        let original = "minimumReleaseAgeExclude:\n  - '@babel/*'\n";
        let out = run_age_cleanup(Some(original), Some(&resolved(&[])));
        assert_eq!(out.as_deref(), Some(original));
    }

    #[test]
    fn removes_the_file_when_the_emptied_block_was_the_only_key() {
        let original = "minimumReleaseAgeExclude:\n  - foo@1.0.0\n";
        let out = run_age_cleanup(Some(original), Some(&resolved(&[])));
        assert_eq!(out, None, "an emptied manifest file must be deleted");
    }

    #[test]
    fn skips_cleanup_without_resolved_versions() {
        let original = "minimumReleaseAgeExclude:\n  - foo@1.0.0\n";
        let out = run_age_cleanup(Some(original), None);
        assert_eq!(out.as_deref(), Some(original));
    }

    #[test]
    fn keeps_an_unparsable_entry_verbatim() {
        let original = "minimumReleaseAgeExclude:\n  - foo@>=1.0.0\n";
        let out = run_age_cleanup(Some(original), Some(&resolved(&[])));
        assert_eq!(out.as_deref(), Some(original));
    }

    /// An empty list has nothing to prune; removing the block would diverge
    /// from the TypeScript implementation, which leaves it untouched.
    #[test]
    fn keeps_an_empty_list_verbatim() {
        let original = "minimumReleaseAgeExclude: []\n";
        let out = run_age_cleanup(Some(original), Some(&resolved(&[])));
        assert_eq!(out.as_deref(), Some(original));
    }

    #[test]
    fn prunes_entries_with_zero_indentation() {
        let original = "minimumReleaseAgeExclude:\n- foo@1.0.0\n- bar@2.0.0\n";
        let out = run_age_cleanup(Some(original), Some(&resolved(&[("foo", &["1.0.0"])])));
        assert_eq!(out.as_deref(), Some("minimumReleaseAgeExclude:\n- foo@1.0.0\n"));
    }

    #[test]
    fn prunes_entries_with_zero_indentation_and_tab_separation() {
        let original = "minimumReleaseAgeExclude:\n-\tfoo@1.0.0\n-\tbar@2.0.0\n";
        let out = run_age_cleanup(Some(original), Some(&resolved(&[("foo", &["1.0.0"])])));
        assert_eq!(out.as_deref(), Some("minimumReleaseAgeExclude:\n-\tfoo@1.0.0\n"));
    }

    #[test]
    fn prunes_entries_with_zero_indentation_and_preserves_comments() {
        let original = "minimumReleaseAgeExcludePrune: true\nminimumReleaseAgeExclude:\n# header\n- foo@1.0.0 # kept\n- bar@2.0.0 # pruned\npackages:\n  - '*'\n";
        let out = run_age_cleanup(Some(original), Some(&resolved(&[("foo", &["1.0.0"])])));
        assert_eq!(
            out.as_deref(),
            Some(
                "minimumReleaseAgeExcludePrune: true\nminimumReleaseAgeExclude:\n# header\n- foo@1.0.0 # kept\npackages:\n  - '*'\n"
            ),
        );
    }

    #[test]
    fn prunes_entries_with_four_space_indentation() {
        let original = "minimumReleaseAgeExclude:\n    - foo@1.0.0\n    - bar@2.0.0\n";
        let out = run_age_cleanup(Some(original), Some(&resolved(&[("foo", &["1.0.0"])])));
        assert_eq!(out.as_deref(), Some("minimumReleaseAgeExclude:\n    - foo@1.0.0\n"));
    }

    #[test]
    fn emptying_zero_indentation_block_removes_it_cleanly() {
        let original = "packages:\n  - '*'\nminimumReleaseAgeExclude:\n- foo@1.0.0\n";
        let out = run_age_cleanup(Some(original), Some(&resolved(&[])));
        assert_eq!(out.as_deref(), Some("packages:\n  - '*'\n"));
    }
}

/// The `trustPolicyExcludePrune` pass: entries of `trustPolicyExclude`
/// are pruned against the versions the freshly resolved lockfile records.
mod trust_policy_exclude_prune {
    use super::run_with;
    use crate::{
        ResolvedPackageVersions,
        UpdateWorkspaceManifestOptions,
    };

    fn resolved(entries: &[(&str, &[&str])]) -> ResolvedPackageVersions {
        entries
            .iter()
            .map(|(name, versions)| {
                (
                    name.to_string(),
                    versions
                        .iter()
                        .map(ToString::to_string)
                        .collect(),
                )
            })
            .collect()
    }

    fn run_trust_cleanup(
        original: Option<&str>,
        resolved: Option<&ResolvedPackageVersions>,
    ) -> Option<String> {
        run_with(
            original,
            &UpdateWorkspaceManifestOptions {
                prune_trust_policy_excludes: resolved,
                ..Default::default()
            },
        )
    }

    #[test]
    fn drops_a_versioned_entry_whose_version_is_no_longer_resolved() {
        let original = "packages:\n  - '*'\ntrustPolicyExclude:\n  - foo@1.0.0\n";
        let out = run_trust_cleanup(Some(original), Some(&resolved(&[("foo", &["2.0.0"])])));
        assert_eq!(out.as_deref(), Some("packages:\n  - '*'\ntrustPolicyExclude:\n  []\n"));
    }

    #[test]
    fn keeps_a_versioned_entry_whose_version_is_resolved() {
        let original = "trustPolicyExclude:\n  - foo@1.0.0\n";
        let out = run_trust_cleanup(Some(original), Some(&resolved(&[("foo", &["1.0.0"])])));
        assert_eq!(out.as_deref(), Some(original));
    }

    #[test]
    fn rewrites_a_narrowed_version_union_canonically() {
        let original = "trustPolicyExclude:\n  - foo@1.0.0 || 2.0.0\n";
        let out = run_trust_cleanup(Some(original), Some(&resolved(&[("foo", &["2.0.0"])])));
        assert_eq!(out.as_deref(), Some("trustPolicyExclude:\n  - foo@2.0.0\n"));
    }

    #[test]
    fn rewrites_a_narrowed_version_union_with_double_quotes_when_workspace_manifest_uses_double_quotes()
     {
        let original = "trustPolicy: \"no-downgrade\"\ntrustPolicyExclude:\n  - \"@scope/foo@1.0.0 || 2.0.0\"\n";
        let out = run_trust_cleanup(Some(original), Some(&resolved(&[("@scope/foo", &["2.0.0"])])));
        assert_eq!(
            out.as_deref(),
            Some("trustPolicy: \"no-downgrade\"\ntrustPolicyExclude:\n  - \"@scope/foo@2.0.0\"\n",),
        );
    }

    #[test]
    fn keeps_a_union_entry_verbatim_when_every_version_is_resolved() {
        let original = "trustPolicyExclude:\n  - foo@2.0.0 || 1.0.0\n";
        let out =
            run_trust_cleanup(Some(original), Some(&resolved(&[("foo", &["1.0.0", "2.0.0"])])));
        assert_eq!(out.as_deref(), Some(original), "no version was dropped, so no rewrite");
    }

    #[test]
    fn drops_a_bare_name_when_the_package_is_absent() {
        let original = "trustPolicyExclude:\n  - foo\n  - bar@1.0.0\n";
        let out = run_trust_cleanup(Some(original), Some(&resolved(&[("bar", &["1.0.0"])])));
        assert_eq!(out.as_deref(), Some("trustPolicyExclude:\n  - bar@1.0.0\n"));
    }

    #[test]
    fn keeps_a_glob_entry_with_no_match() {
        let original = "trustPolicyExclude:\n  - '@babel/*'\n";
        let out = run_trust_cleanup(Some(original), Some(&resolved(&[])));
        assert_eq!(out.as_deref(), Some(original));
    }

    #[test]
    fn keeps_an_empty_list_to_override_inherited_exclusions() {
        let original = "trustPolicyExclude:\n  - foo@1.0.0\n";
        let out = run_trust_cleanup(Some(original), Some(&resolved(&[])));
        assert_eq!(out.as_deref(), Some("trustPolicyExclude:\n  []\n"));
    }

    #[test]
    fn skips_cleanup_without_resolved_versions() {
        let original = "trustPolicyExclude:\n  - foo@1.0.0\n";
        let out = run_trust_cleanup(Some(original), None);
        assert_eq!(out.as_deref(), Some(original));
    }

    #[test]
    fn keeps_an_unparsable_entry_verbatim() {
        let original = "trustPolicyExclude:\n  - foo@>=1.0.0\n";
        let out = run_trust_cleanup(Some(original), Some(&resolved(&[])));
        assert_eq!(out.as_deref(), Some(original));
    }

    #[test]
    fn prunes_both_exclude_lists_when_both_settings_are_on() {
        let original =
            "minimumReleaseAgeExclude:\n  - foo@1.0.0\ntrustPolicyExclude:\n  - bar@1.0.0\n";
        let out = run_with(
            Some(original),
            &UpdateWorkspaceManifestOptions {
                prune_minimum_release_age_excludes: Some(&resolved(&[
                    ("foo", &["1.0.0"]),
                    ("bar", &["1.0.0"]),
                ])),
                prune_trust_policy_excludes: Some(&resolved(&[])),
                ..Default::default()
            },
        );
        assert_eq!(
            out.as_deref(),
            Some("minimumReleaseAgeExclude:\n  - foo@1.0.0\ntrustPolicyExclude:\n  []\n"),
        );
    }

    #[test]
    fn keeps_bare_names_beside_a_negated_entry_in_both_exclude_lists() {
        let original = "minimumReleaseAgeExclude:\n  - unused\n  - '!risky'\ntrustPolicyExclude:\n  - unused\n  - '!risky'\n";
        let out = run_with(
            Some(original),
            &UpdateWorkspaceManifestOptions {
                prune_minimum_release_age_excludes: Some(&resolved(&[])),
                prune_trust_policy_excludes: Some(&resolved(&[])),
                ..Default::default()
            },
        );
        assert_eq!(out.as_deref(), Some(original));
    }

    /// An empty list has nothing to prune; removing the block would diverge
    /// from the TypeScript implementation, which leaves it untouched.
    #[test]
    fn keeps_an_empty_list_verbatim() {
        let original = "trustPolicyExclude: []\n";
        let out = run_trust_cleanup(Some(original), Some(&resolved(&[])));
        assert_eq!(out.as_deref(), Some(original));
    }

    #[test]
    fn keeps_a_surviving_entry_trailing_comment_when_another_entry_is_pruned() {
        let original = "trustPolicyExclude:\n  - foo@1.0.0 # trusted fork\n  - bar@2.0.0\n";
        let out = run_trust_cleanup(Some(original), Some(&resolved(&[("foo", &["1.0.0"])])));
        assert_eq!(out.as_deref(), Some("trustPolicyExclude:\n  - foo@1.0.0 # trusted fork\n"));
    }

    /// A narrowed entry loses its own comment, matching the TypeScript
    /// writer's node reuse.
    #[test]
    fn keeps_a_surviving_entry_comment_when_a_narrowed_entry_is_rewritten() {
        let original =
            "trustPolicyExclude:\n  - foo@1.0.0 || 2.0.0 # both audited\n  - bar@1.0.0 # pinned\n";
        let out = run_trust_cleanup(
            Some(original),
            Some(&resolved(&[("foo", &["2.0.0"]), ("bar", &["1.0.0"])])),
        );
        assert_eq!(
            out.as_deref(),
            Some("trustPolicyExclude:\n  - foo@2.0.0\n  - bar@1.0.0 # pinned\n"),
        );
    }

    #[test]
    fn keeps_a_standalone_comment_above_the_list() {
        let original =
            "trustPolicyExclude:\n  # pinned after the audit\n  - foo@1.0.0\n  - bar@2.0.0\n";
        let out = run_trust_cleanup(Some(original), Some(&resolved(&[("foo", &["1.0.0"])])));
        assert_eq!(
            out.as_deref(),
            Some("trustPolicyExclude:\n  # pinned after the audit\n  - foo@1.0.0\n"),
        );
    }

    /// A comment between two entries belongs to the entry below it, like the
    /// TypeScript writer, so pruning the entry above leaves it in place.
    #[test]
    fn keeps_a_comment_between_entries_when_the_entry_above_is_pruned() {
        let original = "trustPolicyExclude:\n  - foo@1.0.0\n  # reason for bar\n  - bar@2.0.0\n";
        let out = run_trust_cleanup(Some(original), Some(&resolved(&[("bar", &["2.0.0"])])));
        assert_eq!(
            out.as_deref(),
            Some("trustPolicyExclude:\n  # reason for bar\n  - bar@2.0.0\n"),
        );
    }

    #[test]
    fn drops_a_comment_between_entries_with_the_entry_below_it() {
        let original = "trustPolicyExclude:\n  - foo@1.0.0\n  # reason for bar\n  - bar@2.0.0\n";
        let out = run_trust_cleanup(Some(original), Some(&resolved(&[("foo", &["1.0.0"])])));
        assert_eq!(out.as_deref(), Some("trustPolicyExclude:\n  - foo@1.0.0\n"));
    }

    /// A block scalar's body can hold `#`-leading lines that are its value
    /// rather than comments, so such a block is re-rendered whole instead of
    /// reconciled line by line, which would drop those lines with the entry
    /// below them and widen the exclude to the bare `*`.
    #[test]
    fn keeps_a_block_scalar_entry_value_when_another_entry_is_pruned() {
        let original = "trustPolicyExclude:\n  - >-\n    *\n    # note\n  - bar@2.0.0\n";
        let out = run_trust_cleanup(Some(original), Some(&resolved(&[])));
        assert_eq!(out.as_deref(), Some("trustPolicyExclude:\n  - '* # note'\n"));
    }

    #[test]
    fn keeps_a_blank_line_between_entries_when_the_entry_above_is_pruned() {
        let original = "trustPolicyExclude:\n  - foo@1.0.0\n\n  - bar@2.0.0\n";
        let out = run_trust_cleanup(Some(original), Some(&resolved(&[("bar", &["2.0.0"])])));
        assert_eq!(out.as_deref(), Some("trustPolicyExclude:\n\n  - bar@2.0.0\n"));
    }

    #[test]
    fn keeps_document_end_marker_footer_when_an_entry_is_pruned() {
        let original = "trustPolicyExclude:\n- foo@1.0.0\n- bar@2.0.0\n...\n";
        let out = run_trust_cleanup(Some(original), Some(&resolved(&[("foo", &["1.0.0"])])));
        assert_eq!(out.as_deref(), Some("trustPolicyExclude:\n- foo@1.0.0\n...\n"));
    }
}

fn run_prune_unused_permissions(original: Option<&str>, resolved: &[&str]) -> Option<String> {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("pnpm-workspace.yaml");
    if let Some(text) = original {
        std::fs::write(&path, text).expect("write manifest");
    }
    let mut resolved_map = std::collections::BTreeMap::new();
    for name in resolved {
        resolved_map.insert(name.to_string(), std::collections::BTreeSet::new());
    }
    crate::update_workspace_manifest(
        dir.path(),
        &crate::UpdateWorkspaceManifestOptions {
            prune_unused_permissions: Some(&resolved_map),
            ..Default::default()
        },
    )
    .expect("update succeeds");
    path.exists()
        .then(|| std::fs::read_to_string(&path).expect("read manifest"))
}

/// Every writer edits a hand-written single-line flow collection in place,
/// matching what the TypeScript writer's yaml library emits, and refuses a
/// multi-line one rather than dropping the comments between its entries.
mod flow_style;

mod workspace_settings;

mod behavior;

mod configuration;

mod files;

mod security;

mod manifests;

mod dependencies;

mod integrity;

mod quote_style;

mod render;
mod scalar_aliases;

mod permissions;

mod global_packages;

mod includes;

mod batch_equivalence;
