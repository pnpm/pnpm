//! A change intent shared by releases from separate runs. `a@1.1.0`
//! consumed it in an earlier run and has no parked section left. The
//! private `c` releases it now, and `pnpm version -r` deletes it only once
//! the registry shows that a's release carried its entry.

use super::{
    intent_files,
    pnpm,
    run,
};
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use serde_json::json;
use std::{
    fmt::Write as _,
    fs,
};

struct SharedIntent<'a> {
    /// The default registry.
    registry: &'a str,
    /// Whether the default registry is declared `serverType: pnpr`.
    pnpr: bool,
    /// A separate pnpr registry that `a` publishes to.
    notes_registry: Option<&'a str>,
    summary: &'a str,
}

impl SharedIntent<'_> {
    /// Releases `c` and returns whether the intent file was kept.
    fn release_the_rest(&self) -> bool {
        let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
        fs::write(workspace.join(".npmrc"), format!("registry={}\n", self.registry))
            .expect("write .npmrc");
        let pnpr_registries: Vec<&str> = self.pnpr
            .then_some(self.registry)
            .into_iter()
            .chain(self.notes_registry)
            .collect();
        let mut yaml = String::from("packages:\n  - packages/*\n");
        if !pnpr_registries.is_empty() {
            yaml.push_str("registries:\n");
            for registry in pnpr_registries {
                writeln!(yaml, "  '{registry}':\n    serverType: pnpr").expect("write to string");
            }
        }
        fs::write(workspace.join("pnpm-workspace.yaml"), yaml).expect("write pnpm-workspace.yaml");
        fs::write(workspace.join("package.json"), r#"{"name": "root", "private": true}"#)
            .expect("write root package.json");
        let mut a_manifest = json!({ "name": "a", "version": "1.1.0" });
        if let Some(notes_registry) = self.notes_registry {
            a_manifest["publishConfig"] = json!({ "registry": notes_registry });
        }
        for (name, manifest) in
            [("a", a_manifest), ("c", json!({ "name": "c", "version": "0.5.0", "private": true }))]
        {
            let dir = workspace.join("packages").join(name);
            fs::create_dir_all(&dir).expect("create package dir");
            fs::write(dir.join("package.json"), manifest.to_string()).expect("write package.json");
        }
        let changes = workspace.join(".changeset");
        fs::create_dir_all(&changes).expect("create .changeset");
        fs::write(
            changes.join("shared.md"),
            format!("---\na: minor\nc: minor\n---\n\n{}", self.summary),
        )
        .expect("write intent");
        fs::write(
            changes.join("ledger.yaml"),
            "a@1.1.0:\n  dir: packages/a\n  intents:\n    - shared\n",
        )
        .expect("write ledger");

        run(pnpm(&workspace).with_args(["version", "-r", "--no-git-checks"]));
        let kept = intent_files(&workspace) == ["shared.md"];
        drop(root);
        kept
    }
}

const SUMMARY: &str = "Shared change.\n";

fn on_pnpr(server: &mockito::Server) -> bool {
    let registry = format!("{}/", server.url());
    SharedIntent { registry: &registry, pnpr: true, notes_registry: None, summary: SUMMARY }
        .release_the_rest()
}

fn on_npm(server: &mockito::Server, summary: &str) -> bool {
    let registry = format!("{}/", server.url());
    SharedIntent { registry: &registry, pnpr: false, notes_registry: None, summary }
        .release_the_rest()
}

fn mock_version_note(server: &mut mockito::Server, note: &str) -> mockito::Mock {
    server
        .mock("GET", "/a/1.1.0/notes")
        .with_body(note)
        .create()
}

/// a's version note links a publication note with `publication_note`.
fn mock_publication_note(
    server: &mut mockito::Server,
    publication_note: &str,
) -> [mockito::Mock; 2] {
    let version_note = server
        .mock("GET", "/a/1.1.0/notes")
        .with_status(204)
        .with_header("link", r#"</-/publications/example/1/notes>; rel="publication-notes""#)
        .create();
    let publication = server
        .mock("GET", "/-/publications/example/1/notes")
        .with_body(publication_note)
        .create();
    [version_note, publication]
}

fn mock_packument_of_a(server: &mut mockito::Server, tarball_url: &str) -> mockito::Mock {
    server
        .mock("GET", "/a")
        .with_header("content-type", "application/json")
        .with_body(
            json!({
                "name": "a",
                "dist-tags": { "latest": "1.1.0" },
                "versions": {
                    "1.1.0": { "name": "a", "version": "1.1.0", "dist": { "tarball": tarball_url } },
                },
            })
            .to_string(),
        )
        .create()
}

/// The packument of `a@1.1.0` and its tarball, which carries `changelog`.
fn mock_published_a(server: &mut mockito::Server, changelog: &str) -> [mockito::Mock; 2] {
    let tarball_url = format!("{}/a/-/a-1.1.0.tgz", server.url());
    let packument = mock_packument_of_a(server, &tarball_url);
    let tarball = server
        .mock("GET", "/a/-/a-1.1.0.tgz")
        .with_body(tarball_with_changelog(changelog))
        .create();
    [packument, tarball]
}

fn tarball_with_changelog(changelog: &str) -> Vec<u8> {
    let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::default(),
    ));
    for (path, body) in [
        ("package/package.json", r#"{"name": "a", "version": "1.1.0"}"#),
        ("package/CHANGELOG.md", changelog),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_size(body.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, path, body.as_bytes()).expect("append a tarball entry");
    }
    builder
        .into_inner()
        .expect("finish the tar")
        .finish()
        .expect("finish the gzip")
}

#[test]
fn collected_once_the_version_note_holds_the_entry() {
    let mut server = mockito::Server::new();
    let _note = mock_version_note(&mut server, "### Minor Changes\n\n- Shared change.\n");
    assert!(!on_pnpr(&server), "the intent was kept");
}

#[test]
fn kept_while_the_version_note_lacks_the_entry() {
    let mut server = mockito::Server::new();
    let _note = mock_version_note(&mut server, "### Minor Changes\n\n- Something else.\n");
    assert!(on_pnpr(&server), "the intent was deleted");
}

#[test]
fn kept_while_the_version_note_has_only_a_longer_entry() {
    let mut server = mockito::Server::new();
    let _note = mock_version_note(&mut server, "### Minor Changes\n\n- Shared change. And more.\n");
    assert!(on_pnpr(&server), "the intent was deleted");
}

#[test]
fn collected_once_the_publication_note_lists_the_release() {
    let mut server = mockito::Server::new();
    let _notes = mock_publication_note(
        &mut server,
        "### Minor Changes\n\n- Shared change.\n\n  Packages: `a@1.1.0`, `b@1.1.0`\n",
    );
    assert!(!on_pnpr(&server), "the intent was kept");
}

#[test]
fn kept_while_the_publication_note_lists_only_other_releases() {
    let mut server = mockito::Server::new();
    let _notes = mock_publication_note(
        &mut server,
        "### Minor Changes\n\n- Shared change.\n\n  Packages: `b@1.1.0`, `d@1.1.0`\n",
    );
    assert!(on_pnpr(&server), "the intent was deleted");
}

#[test]
fn collected_from_a_separate_notes_registry() {
    let default_registry = mockito::Server::new();
    let mut notes_server = mockito::Server::new();
    let _note = mock_version_note(&mut notes_server, "### Minor Changes\n\n- Shared change.\n");
    let registry = format!("{}/", default_registry.url());
    let notes_registry = format!("{}/", notes_server.url());
    let kept = SharedIntent {
        registry: &registry,
        pnpr: false,
        notes_registry: Some(&notes_registry),
        summary: SUMMARY,
    }
    .release_the_rest();
    assert!(!kept, "the intent was kept");
}

#[test]
fn collected_once_the_tarball_changelog_holds_the_entry_under_its_version() {
    let mut server = mockito::Server::new();
    let _a = mock_published_a(
        &mut server,
        "# a\n\n## 1.1.0\n\n### Minor Changes\n\n- Shared change.\n\n## 1.0.0\n\n- Initial.\n",
    );
    assert!(!on_npm(&server, SUMMARY), "the intent was kept");
}

#[test]
fn kept_while_the_tarball_changelog_holds_the_entry_only_under_an_older_version() {
    let mut server = mockito::Server::new();
    let _a = mock_published_a(
        &mut server,
        "# a\n\n## 1.1.0\n\n### Minor Changes\n\n- Other.\n\n## 1.0.0\n\n- Shared change.\n",
    );
    assert!(on_npm(&server, SUMMARY), "the intent was deleted");
}

#[test]
fn an_entry_without_a_summary_is_collected_once_its_version_is_published() {
    let mut server = mockito::Server::new();
    let _a = mock_published_a(&mut server, "# a\n");
    assert!(!on_npm(&server, ""), "the intent was kept");
}

#[test]
fn an_entry_without_a_summary_is_kept_while_its_version_is_unpublished() {
    let mut server = mockito::Server::new();
    let _packument = server
        .mock("GET", "/a")
        .with_status(404)
        .create();
    assert!(on_npm(&server, ""), "the intent was deleted");
}

#[test]
fn collected_when_its_entry_has_a_heading() {
    let mut server = mockito::Server::new();
    let _a = mock_published_a(
        &mut server,
        "# a\n\n## 1.1.0\n\n### Minor Changes\n\n- Shared change.\n\n  ## Details\n\n  More.\n\n## 1.0.0\n\n- Initial.\n",
    );
    assert!(!on_npm(&server, "Shared change.\n\n## Details\n\nMore.\n"), "the intent was kept");
}

/// The one registry `a@1.1.0` is published on.
#[derive(Clone, Copy)]
enum PublishedOn {
    NotesRegistry,
    DefaultRegistry,
}

/// `a` publishes to a separate pnpr registry. Returns whether the intent of
/// an entry without a summary was kept.
fn release_without_a_summary_to_a_separate_notes_registry(published_on: PublishedOn) -> bool {
    let mut default_registry = mockito::Server::new();
    let mut notes_server = mockito::Server::new();
    let (published, unpublished) = match published_on {
        PublishedOn::NotesRegistry => (&mut notes_server, &mut default_registry),
        PublishedOn::DefaultRegistry => (&mut default_registry, &mut notes_server),
    };
    let _packument = mock_packument_of_a(published, "http://localhost/a-1.1.0.tgz");
    let _missing = unpublished
        .mock("GET", "/a")
        .with_status(404)
        .create();
    let registry = format!("{}/", default_registry.url());
    let notes_registry = format!("{}/", notes_server.url());
    SharedIntent {
        registry: &registry,
        pnpr: false,
        notes_registry: Some(&notes_registry),
        summary: "",
    }
    .release_the_rest()
}

#[test]
fn an_entry_without_a_summary_is_collected_once_published_on_its_notes_registry() {
    assert!(
        !release_without_a_summary_to_a_separate_notes_registry(PublishedOn::NotesRegistry),
        "the intent was kept",
    );
}

#[test]
fn an_entry_without_a_summary_is_kept_while_published_only_on_another_registry() {
    assert!(
        release_without_a_summary_to_a_separate_notes_registry(PublishedOn::DefaultRegistry),
        "the intent was deleted",
    );
}

#[test]
fn kept_while_the_entry_is_only_under_an_older_heading_indented_by_one_space() {
    let mut server = mockito::Server::new();
    let _a = mock_published_a(
        &mut server,
        "# a\n\n## 1.1.0\n\n- Other.\n\n ## 1.0.0\n\n- Shared change.\n",
    );
    assert!(on_npm(&server, SUMMARY), "the intent was deleted");
}
