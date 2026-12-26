#![allow(
    clippy::disallowed_methods,
    reason = "test setup starts processes the executor does not run"
)]

use pretty_assertions::assert_eq;
use tempfile::tempdir;

use super::{
    PackageManifest,
    ReadmeKind,
    is_preferred_readme,
    readme_kind,
};

#[expect(
    clippy::needless_pass_by_value,
    reason = "test helper called from multiple sites with owned literals; by-value keeps the call sites clean"
)]
fn manifest_from_json(value: serde_json::Value) -> (PackageManifest, tempfile::TempDir) {
    let dir = tempdir().unwrap();
    let path = dir.path().join("package.json");
    std::fs::write(&path, value.to_string()).unwrap();
    (PackageManifest::from_path(path).unwrap(), dir)
}

#[test]
fn recognizes_npm_readme_file_names() {
    for name in ["README.md", "readme.MD"] {
        assert_eq!(readme_kind(name), Some(ReadmeKind::ReadmeMd), "{name}");
    }
    for name in ["readme.markdown", "README.mdown", "README.a", "README.", "README.x.md"] {
        assert_eq!(readme_kind(name), Some(ReadmeKind::Markdown), "{name}");
    }
    assert_eq!(readme_kind("README"), Some(ReadmeKind::Bare));
    for name in ["readme", "README.txt", "README.md.bak", "NOTREADME.md", "README.am", "README.aa"]
    {
        assert_eq!(readme_kind(name), None, "{name}");
    }
}

#[test]
fn prefers_higher_readme_kinds_then_lower_file_names() {
    assert!(is_preferred_readme((ReadmeKind::Bare, "README"), None));
    assert!(is_preferred_readme(
        (ReadmeKind::ReadmeMd, "README.md"),
        Some((ReadmeKind::Markdown, "README.a"))
    ));
    assert!(!is_preferred_readme(
        (ReadmeKind::Bare, "README"),
        Some((ReadmeKind::Markdown, "README.mdown"))
    ));
    assert!(is_preferred_readme(
        (ReadmeKind::Markdown, "README.markdown"),
        Some((ReadmeKind::Markdown, "README.mdown"))
    ));
    assert!(!is_preferred_readme(
        (ReadmeKind::Markdown, "README.mdown"),
        Some((ReadmeKind::Markdown, "README.markdown"))
    ));
    assert!(is_preferred_readme(
        (ReadmeKind::ReadmeMd, "README.md"),
        Some((ReadmeKind::ReadmeMd, "README.md"))
    ));
}

/// UTF-8 byte order puts U+E000 before U+1F600; UTF-16 code-unit order,
/// which the TypeScript CLI uses, puts it after.
#[test]
fn breaks_readme_ties_in_utf16_order() {
    assert!(is_preferred_readme(
        (ReadmeKind::Markdown, "README.😀.md"),
        Some((ReadmeKind::Markdown, "README.\u{E000}.md"))
    ));
    assert!(!is_preferred_readme(
        (ReadmeKind::Markdown, "README.\u{E000}.md"),
        Some((ReadmeKind::Markdown, "README.😀.md"))
    ));
}

mod behavior;

mod manifests;

mod authorization;

mod dependencies;

mod runtime;

mod files;

mod lockfile;

mod yaml;

mod json5;

mod raw;

mod bundled_manifest;
