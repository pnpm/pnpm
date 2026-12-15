use super::{
    Host,
    PackError,
    PackOptions,
    PackResult,
    format_pack_output,
    to_pack_result_json,
};
use crate::{
    capabilities::{
        FsAtomicWrite,
        FsCreateDirAll,
        FsFileLen,
        FsIsExecutable,
        FsReadFile,
    },
    manifest_entry::is_manifest_entry,
};
use flate2::read::GzDecoder;
use pnpm_config::NodeLinker;
use pnpm_reporter::{
    LogEvent,
    Reporter,
    SilentReporter,
};
use serde_json::{
    Value,
    json,
};
use std::{
    collections::{
        BTreeMap,
        HashMap,
    },
    io,
    path::Path,
    sync::Mutex,
};
use tempfile::{
    TempDir,
    tempdir,
};

/// Minimal single-project fixture: a `package.json` plus whatever extra
/// files the caller writes. `ignore_scripts` defaults to `true` so the
/// happy-path tests don't shell out to `node`.
fn fixture(manifest: &Value) -> (TempDir, PackOptions) {
    let dir = tempdir().unwrap();
    std::fs::write(
        dir.path().join("package.json"),
        serde_json::to_string_pretty(manifest).unwrap(),
    )
    .unwrap();
    let opts = PackOptions {
        dir: dir.path().to_path_buf(),
        workspace_dir: None,
        scripts: crate::PackScripts {
            ignore: true,
            prepared: false,
            unsafe_perm: true,
            user_agent: "pacquet".to_string(),
            extra_bin_paths: Vec::new(),
            extra_env: HashMap::new(),
        },
        manifest: crate::PackManifestOptions {
            catalogs: BTreeMap::new(),
            catalogs_dir: None,
            embed_readme: false,
            node_linker: NodeLinker::Isolated,
            skip_obfuscation: false,
            before_packing_hooks: Vec::new(),
            workspace_packages: None,
            bumped_workspace_packages: None,
        },
        output: crate::PackOutputOptions {
            gzip_level: None,
            dry_run: false,
            base_dir: None,
            destination: None,
            out: None,
            injected_files: Vec::new(),
            locks: None,
        },
    };
    (dir, opts)
}

/// Block on the async [`super::api`] so the synchronous `#[test]`
/// functions can drive it. These fixtures configure no pnpmfiles, so
/// the `beforePacking` loop is a no-op and a bare current-thread runtime
/// is enough.
fn api<Reporter, Sys>(opts: &PackOptions) -> Result<PackResult, PackError>
where
    Reporter: pnpm_reporter::Reporter,
    Sys: FsReadFile + FsFileLen + FsCreateDirAll + FsAtomicWrite + FsIsExecutable,
{
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(super::api::<Reporter, Sys>(opts))
}

fn touch(dir: &Path, rel: &str, contents: &str) {
    let path = dir.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, contents).unwrap();
}

/// Read the entry names out of a written `.tgz` for assertions.
fn tarball_entry_names(tarball: &Path) -> Vec<String> {
    let file = std::fs::File::open(tarball).unwrap();
    let mut archive = tar::Archive::new(GzDecoder::new(file));
    archive
        .entries()
        .unwrap()
        .map(|entry| {
            entry
                .unwrap()
                .path()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

// Read the raw 512-byte tar header for one entry. The `tar` crate accepts
// every header form (NUL or `0` typeflags, GNU or POSIX magic), so checking
// decoded values would not catch an archive-format regression here.
fn tarball_entry_header(tarball: &Path, entry_name: &str) -> [u8; 512] {
    let file = std::fs::File::open(tarball).unwrap();
    let mut archive = tar::Archive::new(GzDecoder::new(file));
    for entry in archive.entries().unwrap() {
        let entry = entry.unwrap();
        if entry.path().unwrap().to_str() == Some(entry_name) {
            return *entry.header().as_bytes();
        }
    }
    panic!("entry {entry_name:?} not found in {}", tarball.display());
}

/// Read one entry's UTF-8 contents out of a written `.tgz`.
fn tarball_entry_content(tarball: &Path, entry_name: &str) -> Option<String> {
    let file = std::fs::File::open(tarball).unwrap();
    let mut archive = tar::Archive::new(GzDecoder::new(file));
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        if entry.path().unwrap().to_str() == Some(entry_name) {
            let mut contents = String::new();
            io::Read::read_to_string(&mut entry, &mut contents).unwrap();
            return Some(contents);
        }
    }
    None
}

fn tarball_entry_mode(tarball: &Path, entry_name: &str) -> u32 {
    let file = std::fs::File::open(tarball).unwrap();
    let mut archive = tar::Archive::new(GzDecoder::new(file));
    for entry in archive.entries().unwrap() {
        let entry = entry.unwrap();
        if entry.path().unwrap().to_str() == Some(entry_name) {
            return entry.header().mode().unwrap();
        }
    }
    panic!("entry {entry_name:?} not found in {}", tarball.display());
}

#[cfg(unix)]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "macOS file systems reject file names that are not valid UTF-8"
)]
#[test]
fn packs_a_file_whose_name_is_not_utf8() {
    use std::os::unix::ffi::OsStrExt;
    let (dir, opts) = fixture(&json!({ "name": "foo", "version": "1.0.0" }));
    let file_name = std::ffi::OsStr::from_bytes(b"latin1-\xe9.txt");
    std::fs::write(dir.path().join(file_name), "data").unwrap();
    std::os::unix::fs::symlink(file_name, dir.path().join("link.txt")).unwrap();

    api::<SilentReporter, Host>(&opts).unwrap();

    let tarball = dir.path().join("foo-1.0.0.tgz");
    assert_eq!(tarball_entry_content(&tarball, "package/latin1-�.txt").as_deref(), Some("data"));
    let file = std::fs::File::open(&tarball).unwrap();
    let mut archive = tar::Archive::new(GzDecoder::new(file));
    let link = archive
        .entries()
        .unwrap()
        .map(Result::unwrap)
        .find(|entry| entry.path_bytes().as_ref() == b"package/link.txt")
        .unwrap();
    assert_eq!(link.link_name_bytes().as_deref(), Some("latin1-�.txt".as_bytes()));
}

#[test]
fn injected_files_are_packed_and_supersede_an_on_disk_entry() {
    let (dir, mut opts) = fixture(&json!({ "name": "foo", "version": "1.1.0" }));
    // A stale committed CHANGELOG.md that the composed entry must replace.
    touch(dir.path(), "CHANGELOG.md", "# foo\n\nstale committed changelog\n");
    let composed = "# foo\n\n## 1.1.0\n\n### Minor Changes\n\n- A feature.\n";
    opts.output.injected_files =
        vec![("package/CHANGELOG.md".to_string(), composed.as_bytes().to_vec())];

    let result = api::<SilentReporter, Host>(&opts).unwrap();
    assert!(result.contents.contains(&"CHANGELOG.md".to_string()));

    let tarball = dir.path().join("foo-1.1.0.tgz");
    // Exactly one CHANGELOG.md entry, carrying the composed content.
    let names = tarball_entry_names(&tarball);
    assert_eq!(
        names
            .iter()
            .filter(|name| *name == "package/CHANGELOG.md")
            .count(),
        1,
    );
    assert_eq!(tarball_entry_content(&tarball, "package/CHANGELOG.md").as_deref(), Some(composed));
}

/// The workspace-root LICENSE and the injected `mmm.txt` join the pack
/// after the packlist walk, so they exercise the ordering of entries the
/// maps carry last. The expected order is not byte order, which would put
/// `B.txt` before `a.txt` and `LICENSE` before `dir/`.
#[test]
fn tarball_entries_are_written_in_compression_order() {
    let workspace = tempdir().unwrap();
    std::fs::write(workspace.path().join("LICENSE"), "MIT").unwrap();
    let (dir, mut opts) = fixture(&json!({ "name": "foo", "version": "1.0.0" }));
    touch(dir.path(), "zzz.txt", "z\n");
    touch(dir.path(), "dir/x.js", "x\n");
    touch(dir.path(), "B.txt", "B\n");
    touch(dir.path(), "a.txt", "a\n");
    opts.workspace_dir = Some(workspace.path().to_path_buf());
    opts.output.injected_files = vec![("package/mmm.txt".to_string(), b"m\n".to_vec())];

    api::<SilentReporter, Host>(&opts).unwrap();

    let names = tarball_entry_names(&dir.path().join("foo-1.0.0.tgz"));
    assert_eq!(
        names,
        vec![
            "package/LICENSE".to_string(),
            "package/dir/x.js".into(),
            "package/package.json".into(),
            "package/a.txt".into(),
            "package/B.txt".into(),
            "package/mmm.txt".into(),
            "package/zzz.txt".into(),
        ],
    );
}

/// Template collections carry the same file names in many directories
/// with identical or near-identical contents. Grouping by extension and
/// basename keeps those copies adjacent, which is the whole point of the
/// order: a path-ordered archive scatters them beyond DEFLATE's window.
#[test]
fn duplicate_named_files_are_adjacent_for_compression() {
    let (dir, opts) = fixture(&json!({ "name": "foo", "version": "1.0.0" }));
    touch(dir.path(), "template-a/hero.png", "png-bytes");
    touch(dir.path(), "template-b/hero.png", "png-bytes");
    touch(dir.path(), "template-a/index.html", "<html>a</html>\n");
    touch(dir.path(), "template-b/index.html", "<html>b</html>\n");

    api::<SilentReporter, Host>(&opts).unwrap();

    let names = tarball_entry_names(&dir.path().join("foo-1.0.0.tgz"));
    assert_eq!(
        names,
        vec![
            "package/template-a/index.html".to_string(),
            "package/template-b/index.html".into(),
            "package/package.json".into(),
            "package/template-a/hero.png".into(),
            "package/template-b/hero.png".into(),
        ],
    );
}

/// The verdicts `String.prototype.localeCompare(b, 'en')` gives in Node,
/// which pnpm 11 sorts packed paths with. Code-point order disagrees with
/// every one of these but the last two: it puts the digit ahead of `_`,
/// `-` ahead of `_`, `-` ahead of the space, and every accented letter
/// past `z`.
#[test]
fn en_collator_matches_javascript_locale_compare() {
    use super::collation::en_collator;
    use std::cmp::Ordering;

    let en = en_collator();
    let collator = en.as_borrowed();
    assert_eq!(collator.compare("é.txt", "z.txt"), Ordering::Less);
    assert_eq!(collator.compare("ä.txt", "b.txt"), Ordering::Less);
    assert_eq!(collator.compare("_a.js", "1a.js"), Ordering::Less);
    assert_eq!(collator.compare("a-b.js", "a_b.js"), Ordering::Greater);
    assert_eq!(collator.compare("a b.js", "a-b.js"), Ordering::Less);
    assert_eq!(collator.compare("readme.md", "README.md"), Ordering::Less);
    assert_eq!(collator.compare("a.txt", "B.txt"), Ordering::Less);
    assert_eq!(collator.compare("dir/x.js", "LICENSE"), Ordering::Less);
    assert_eq!(collator.compare("a.txt", "a.txt"), Ordering::Equal);
}

/// `en_collator` leaves out the per-locale tailorings, so it must order
/// strings exactly as ICU4X's full compiled `en` collator does.
#[test]
fn en_collator_matches_full_compiled_en_collation() {
    use super::collation::en_collator;
    use icu_collator::{
        CollatorBorrowed,
        options::CollatorOptions,
    };
    use icu_locale_core::locale;

    let full = CollatorBorrowed::try_new(locale!("en").into(), CollatorOptions::default()).unwrap();
    let en = en_collator();
    let root = en.as_borrowed();
    let mut by_full: Vec<String> = ('\u{20}'..='⓿')
        .flat_map(|char| [char.to_string(), format!("{char}\u{301}")])
        .collect();
    let mut by_root = by_full.clone();
    by_full.sort_by(|left, right| full.compare(left, right));
    by_root.sort_by(|left, right| root.compare(left, right));
    assert!(by_full == by_root, "root-only `en` collation diverges from the full data");
}

/// A name ending in a bare dot has the extension `.`, which sorts ahead of
/// every real extension but behind no extension at all. Such a name cannot
/// be created on Windows, so the key is pinned directly rather than through
/// a fixture.
#[test]
fn extname_keys_a_trailing_dot_apart_from_no_extension() {
    use super::tarball::extname;

    assert_eq!(extname("archive."), ".");
    assert_eq!(extname("archive"), "");
    assert_eq!(extname(".npmrc"), "");
    assert_eq!(extname("archive.tar.gz"), ".gz");
}

/// The packed manifest comes from memory rather than from its on-disk file,
/// but `publishConfig.executableFiles` names it by source path, so listing
/// it there must keep marking it executable in the archive.
#[test]
fn manifest_named_in_executable_files_is_packed_executable() {
    let (dir, opts) = fixture(&json!({
        "name": "foo",
        "version": "1.0.0",
        "publishConfig": { "executableFiles": ["package.json"] },
    }));

    api::<SilentReporter, Host>(&opts).unwrap();

    let mode = tarball_entry_mode(&dir.path().join("foo-1.0.0.tgz"), "package/package.json");
    assert_eq!(mode, 0o755);
}

#[test]
fn executable_files_apply_with_a_relative_package_dir() {
    let (dir, mut opts) = fixture(&json!({
        "name": "foo",
        "version": "1.0.0",
        "publishConfig": { "executableFiles": ["tool.sh"] },
    }));
    touch(dir.path(), "tool.sh", "#!/bin/sh\necho hi\n");
    let cwd = std::env::current_dir().unwrap();
    opts.dir = Path::new(".").join(pathdiff::diff_paths(dir.path(), &cwd).unwrap());

    api::<SilentReporter, Host>(&opts).unwrap();
    let mode = tarball_entry_mode(&dir.path().join("foo-1.0.0.tgz"), "package/tool.sh");
    assert_eq!(mode, 0o755);

    touch(dir.path(), "tool.sh", "#!/bin/sh\r\necho hi\r\n");
    let err = api::<SilentReporter, Host>(&opts).expect_err("CRLF shebang must be rejected");
    assert!(matches!(err, PackError::BinCrlf { .. }), "{err}");
}

#[test]
#[cfg(unix)]
fn on_disk_executable_file_is_packed_executable() {
    use std::os::unix::fs::PermissionsExt;

    let (dir, opts) = fixture(&json!({
        "name": "foo",
        "version": "1.0.0",
        "files": ["scripts/run.sh", "index.js"],
    }));
    touch(dir.path(), "scripts/run.sh", "#!/bin/sh\necho hi\n");
    touch(dir.path(), "index.js", "module.exports = 1;\n");

    std::fs::set_permissions(
        dir.path().join("scripts/run.sh"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();

    api::<SilentReporter, Host>(&opts).unwrap();

    let mode = tarball_entry_mode(&dir.path().join("foo-1.0.0.tgz"), "package/scripts/run.sh");
    assert_eq!(mode, 0o755);

    let js_mode = tarball_entry_mode(&dir.path().join("foo-1.0.0.tgz"), "package/index.js");
    assert_eq!(js_mode, 0o644);
}

/// A `publishConfig.name` rename has to reach the tarball filename and the
/// packed manifest together, the registry derives the published package from
/// the manifest, so a filename naming the workspace package would name a
/// different artifact than the one inside it.
#[test]
fn publish_config_name_renames_the_tarball_and_the_packed_manifest() {
    let (dir, opts) = fixture(&json!({
        "name": "pacquet",
        "version": "1.2.3",
        "publishConfig": { "name": "pnpm" },
    }));
    touch(dir.path(), "index.js", "module.exports = 1\n");

    let result = api::<SilentReporter, Host>(&opts).unwrap();

    assert!(result.tarball_path.ends_with("pnpm-1.2.3.tgz"), "{:?}", result.tarball_path);
    let tarball = dir.path().join("pnpm-1.2.3.tgz");
    let manifest = tarball_entry_content(&tarball, "package/package.json")
        .expect("the tarball carries a manifest");
    let manifest: serde_json::Value = serde_json::from_str(&manifest).unwrap();
    assert_eq!(manifest["name"], json!("pnpm"));
    assert_eq!(manifest.get("publishConfig"), None);
}

#[test]
fn packs_a_basic_package_to_a_tarball() {
    let (dir, opts) = fixture(&json!({ "name": "foo", "version": "1.2.3" }));
    touch(dir.path(), "index.js", "module.exports = 1\n");

    let result = api::<SilentReporter, Host>(&opts).unwrap();

    assert_eq!(result.tarball_path, "foo-1.2.3.tgz");
    assert_eq!(result.contents, vec!["index.js".to_string(), "package.json".into()]);

    let tarball = dir.path().join("foo-1.2.3.tgz");
    assert!(tarball.is_file(), "tarball should be written to the project dir");
    let mut names = tarball_entry_names(&tarball);
    names.sort();
    assert_eq!(names, vec!["package/index.js".to_string(), "package/package.json".into()]);
}

#[test]
fn omits_default_excluded_swap_and_apple_double_files() {
    let (dir, opts) = fixture(&json!({ "name": "foo", "version": "1.2.3" }));
    touch(dir.path(), "index.js", "");
    touch(dir.path(), ".index.js.swp", "");
    touch(dir.path(), "._index.js", "");
    touch(dir.path(), "lib/a.js", "");
    touch(dir.path(), "lib/._a.js", "");
    touch(dir.path(), "lib/.a.js.swp", "");

    api::<SilentReporter, Host>(&opts).unwrap();

    let mut names = tarball_entry_names(&dir.path().join("foo-1.2.3.tgz"));
    names.sort();
    assert_eq!(
        names,
        vec![
            "package/index.js".to_string(),
            "package/lib/a.js".into(),
            "package/package.json".into(),
        ],
    );
}

#[test]
fn packs_regular_files_with_posix_ustar_headers() {
    let (dir, opts) = fixture(&json!({ "name": "foo", "version": "1.2.3" }));
    touch(dir.path(), "index.js", "module.exports = 1\n");

    api::<SilentReporter, Host>(&opts).unwrap();

    let tarball = dir.path().join("foo-1.2.3.tgz");
    for entry_name in ["package/index.js", "package/package.json"] {
        let header = tarball_entry_header(&tarball, entry_name);
        assert_eq!(header[156], b'0', "{entry_name} should use the POSIX regular-file typeflag");
        assert_eq!(
            &header[257..263],
            b"ustar\0",
            "{entry_name} should carry the POSIX ustar magic",
        );
        assert_eq!(&header[263..265], b"00", "{entry_name} should carry the POSIX ustar version");
    }
}

/// A symlink planted at the output `.tgz` path must not be followed:
/// the atomic temp-file + rename replaces the symlink with the real
/// tarball, leaving the symlink's target untouched. Otherwise a
/// repo-controlled symlink could redirect the write to clobber an
/// arbitrary file.
#[cfg(unix)]
#[test]
fn symlinked_output_path_is_not_followed() {
    let (dir, opts) = fixture(&json!({ "name": "foo", "version": "1.0.0" }));
    let outside = tempdir().unwrap();
    let target = outside.path().join("victim.txt");
    std::fs::write(&target, "do not overwrite").unwrap();
    let tarball_path = dir.path().join("foo-1.0.0.tgz");
    std::os::unix::fs::symlink(&target, &tarball_path).unwrap();

    api::<SilentReporter, Host>(&opts).unwrap();

    assert_eq!(std::fs::read_to_string(&target).unwrap(), "do not overwrite");
    assert!(
        !std::fs::symlink_metadata(&tarball_path)
            .unwrap()
            .file_type()
            .is_symlink(),
    );
    assert!(!tarball_entry_names(&tarball_path).is_empty());
}

#[test]
fn scoped_name_normalizes_the_tarball_filename() {
    let (dir, opts) = fixture(&json!({ "name": "@scope/foo", "version": "0.1.0" }));
    let result = api::<SilentReporter, Host>(&opts).unwrap();
    assert_eq!(result.tarball_path, "scope-foo-0.1.0.tgz");
    assert!(
        dir.path()
            .join("scope-foo-0.1.0.tgz")
            .is_file(),
    );
}

#[test]
fn build_metadata_is_stripped_from_the_packed_version() {
    let (dir, opts) = fixture(&json!({ "name": "foo", "version": "1.0.0+build.7" }));
    let result = api::<SilentReporter, Host>(&opts).unwrap();
    assert_eq!(result.published_manifest["version"], json!("1.0.0"));
    assert_eq!(result.tarball_path, "foo-1.0.0.tgz");
    assert!(
        dir.path()
            .join("foo-1.0.0.tgz")
            .is_file(),
    );
}

#[test]
fn manifest_entry_is_the_published_manifest_not_the_on_disk_one() {
    let (dir, opts) = fixture(&json!({
        "name": "foo",
        "version": "1.0.0",
        "pnpm": { "overrides": {} },
        "scripts": { "prepack": "tsc" },
    }));

    api::<SilentReporter, Host>(&opts).unwrap();

    // The obfuscated `pnpm` field and the publish-lifecycle `prepack`
    // script must be absent from the manifest packed inside the tarball.
    let tarball = dir.path().join("foo-1.0.0.tgz");
    let file = std::fs::File::open(&tarball).unwrap();
    let mut archive = tar::Archive::new(GzDecoder::new(file));
    let mut packed_manifest = None;
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        if entry.path().unwrap().to_string_lossy() == "package/package.json" {
            let mut buf = String::new();
            io::Read::read_to_string(&mut entry, &mut buf).unwrap();
            packed_manifest = Some(serde_json::from_str::<Value>(&buf).unwrap());
        }
    }
    let packed = packed_manifest.expect("tarball carries package/package.json");
    assert!(packed.get("pnpm").is_none());
    assert!(
        packed
            .get("scripts")
            .and_then(|s| s.get("prepack"))
            .is_none(),
    );
    assert_eq!(packed["version"], json!("1.0.0"));
}

#[test]
fn readme_is_reported_for_the_registry_but_kept_out_of_the_tarball_manifest() {
    let (dir, opts) = fixture(&json!({ "name": "foo", "version": "1.0.0" }));
    touch(dir.path(), "README.md", "# Hello\n");
    // `embed_readme` defaults to `false` in the fixture.

    let result = api::<SilentReporter, Host>(&opts).unwrap();

    // The manifest reported for publishing carries the readme, matching the npm CLI...
    assert_eq!(result.published_manifest["readme"], json!("# Hello\n"));

    // ...but the package.json packed into the tarball stays clean.
    let tarball = dir.path().join("foo-1.0.0.tgz");
    let file = std::fs::File::open(&tarball).unwrap();
    let mut archive = tar::Archive::new(GzDecoder::new(file));
    let mut packed_manifest = None;
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        if entry.path().unwrap().to_string_lossy() == "package/package.json" {
            let mut buf = String::new();
            io::Read::read_to_string(&mut entry, &mut buf).unwrap();
            packed_manifest = Some(serde_json::from_str::<Value>(&buf).unwrap());
        }
    }
    let packed = packed_manifest.expect("tarball carries package/package.json");
    assert!(packed.get("readme").is_none(), "readme must not be embedded in the tarball manifest");
}

#[test]
fn dry_run_reports_without_writing_a_tarball() {
    let (dir, mut opts) = fixture(&json!({ "name": "foo", "version": "1.0.0" }));
    touch(dir.path(), "index.js", "x\n");
    opts.output.dry_run = true;

    let result = api::<SilentReporter, Host>(&opts).unwrap();

    assert!(
        !dir.path()
            .join("foo-1.0.0.tgz")
            .exists(),
        "dry run must not write a tarball",
    );
    assert_eq!(result.contents, vec!["index.js".to_string(), "package.json".into()]);
    assert!(result.unpacked_size > 0);
}

#[test]
fn unpacked_size_sums_file_and_manifest_bytes() {
    let (dir, opts) = fixture(&json!({ "name": "foo", "version": "1.0.0" }));
    touch(dir.path(), "index.js", "0123456789"); // 10 bytes

    let result = api::<SilentReporter, Host>(&opts).unwrap();

    let manifest_len = serde_json::to_string_pretty(&result.published_manifest).unwrap().len();
    assert_eq!(result.unpacked_size, manifest_len as u64 + 10);
}

#[test]
fn files_field_restricts_the_tarball_contents() {
    let (dir, opts) = fixture(&json!({
        "name": "foo",
        "version": "1.0.0",
        "files": ["dist"],
    }));
    touch(dir.path(), "dist/index.js", "x\n");
    touch(dir.path(), "src/index.ts", "x\n");

    let result = api::<SilentReporter, Host>(&opts).unwrap();
    assert_eq!(result.contents, vec!["dist/index.js".to_string(), "package.json".into()]);
}

#[test]
fn files_field_restricts_the_tarball_contents_with_package_yaml() {
    let (dir, opts) = fixture(&json!({}));
    std::fs::remove_file(dir.path().join("package.json")).unwrap();
    std::fs::write(
        dir.path().join("package.yaml"),
        "name: foo\nversion: 1.0.0\nfiles:\n  - dist\n",
    )
    .unwrap();
    touch(dir.path(), "dist/index.js", "x\n");
    touch(dir.path(), "src/index.ts", "x\n");

    let result = api::<SilentReporter, Host>(&opts).unwrap();
    assert_eq!(result.contents, vec!["dist/index.js".to_string(), "package.json".into()]);
    let mut entry_names = tarball_entry_names(&dir.path().join("foo-1.0.0.tgz"));
    entry_names.sort();
    assert_eq!(entry_names, vec!["package/dist/index.js", "package/package.json"]);
}

#[test]
fn uppercase_manifest_names_ship_as_ordinary_files() {
    let (dir, opts) = fixture(&json!({
        "name": "foo",
        "version": "1.0.0",
        "files": ["dist"],
    }));
    touch(dir.path(), "PACKAGE.YAML", "not a manifest\n");
    touch(dir.path(), "dist/index.js", "x\n");

    let result = api::<SilentReporter, Host>(&opts).unwrap();
    assert_eq!(
        result.contents,
        vec!["dist/index.js".to_string(), "package.json".into(), "PACKAGE.YAML".into()],
    );
    let mut entry_names = tarball_entry_names(&dir.path().join("foo-1.0.0.tgz"));
    entry_names.sort();
    assert_eq!(
        entry_names,
        vec!["package/PACKAGE.YAML", "package/dist/index.js", "package/package.json"],
    );
}

#[test]
fn matches_manifest_entries_at_root() {
    assert!(is_manifest_entry("package/package.json"));
    assert!(is_manifest_entry("package/package.yaml"));
    assert!(is_manifest_entry("package/package.json5"));

    assert!(!is_manifest_entry("package/sub/package.json"));
    assert!(!is_manifest_entry("other/package.json"));
    assert!(!is_manifest_entry("package/package.js"));
}

#[test]
fn uppercase_manifest_names_are_not_manifest_entries() {
    assert!(!is_manifest_entry("package/PACKAGE.JSON"));
    assert!(!is_manifest_entry("package/PACKAGE.YAML"));
    assert!(!is_manifest_entry("package/PACKAGE.JSON5"));
}

#[test]
fn files_field_entries_do_not_match_at_depth() {
    let (dir, opts) = fixture(&json!({
        "name": "foo",
        "version": "1.0.0",
        "files": ["src"],
    }));
    touch(dir.path(), "src/index.js", "x\n");
    touch(dir.path(), "example/src/App.js", "x\n");

    let result = api::<SilentReporter, Host>(&opts).unwrap();
    assert_eq!(result.contents, vec!["package.json".to_string(), "src/index.js".into()]);
}

#[test]
fn files_field_entry_naming_a_file_survives_an_ancestor_exclusion() {
    let (dir, opts) = fixture(&json!({
        "name": "foo",
        "version": "1.0.0",
        "files": ["**", "!dist", "dist/index.d.ts"],
    }));
    touch(dir.path(), "app.js", "x\n");
    touch(dir.path(), "dist/app.js", "x\n");
    touch(dir.path(), "dist/index.d.ts", "x\n");

    let result = api::<SilentReporter, Host>(&opts).unwrap();
    assert_eq!(
        result.contents,
        vec!["app.js".to_string(), "dist/index.d.ts".into(), "package.json".into()],
    );
}

#[test]
fn missing_name_is_rejected() {
    let (_dir, opts) = fixture(&json!({ "version": "1.0.0" }));
    assert!(matches!(api::<SilentReporter, Host>(&opts), Err(PackError::PackageNameNotFound)));
}

#[test]
fn missing_version_is_rejected() {
    let (_dir, opts) = fixture(&json!({ "name": "foo" }));
    assert!(matches!(api::<SilentReporter, Host>(&opts), Err(PackError::PackageVersionNotFound)));
}

#[test]
fn invalid_package_name_is_rejected() {
    let (_dir, opts) = fixture(&json!({ "name": "Foo BAR", "version": "1.0.0" }));
    assert!(matches!(
        api::<SilentReporter, Host>(&opts),
        Err(PackError::InvalidPackageName { .. })
    ));
}

#[test]
fn invalid_publish_config_name_is_rejected() {
    // The rename never passes the check on the manifest name, and it lands in
    // the default `<name>-<version>.tgz` filename, so a separator in it would
    // write the tarball outside the destination directory.
    for published in ["Foo BAR", "../../evil", r"..\..\evil", "@a/b/c"] {
        let (_dir, opts) = fixture(&json!({
            "name": "foo",
            "version": "1.0.0",
            "publishConfig": { "name": published },
        }));
        assert!(
            matches!(api::<SilentReporter, Host>(&opts), Err(PackError::InvalidPackageName { .. })),
            "publishConfig.name {published:?} should be rejected",
        );
    }
}

#[test]
fn version_with_path_separator_is_rejected() {
    // A separator in the manifest version would smuggle path components
    // into the default `<name>-<version>.tgz` filename and write the
    // tarball outside the destination directory.
    for version in ["../../evil", "1.0.0/../../evil", r"..\..\evil"] {
        let (_dir, opts) = fixture(&json!({ "name": "foo", "version": version }));
        assert!(
            matches!(
                api::<SilentReporter, Host>(&opts),
                Err(PackError::InvalidPackageVersion { .. })
            ),
            "version {version:?} should be rejected",
        );
    }
}

#[test]
fn out_and_pack_destination_together_is_rejected() {
    let (_dir, mut opts) = fixture(&json!({ "name": "foo", "version": "1.0.0" }));
    opts.output.out = Some("%s.tgz".to_string());
    opts.output.destination = Some("dest".to_string());
    assert!(matches!(api::<SilentReporter, Host>(&opts), Err(PackError::OutAndPackDestination)));
}

#[test]
fn bundle_dependencies_false_is_allowed_without_hoisted() {
    let (_dir, opts) = fixture(&json!({
        "name": "foo",
        "version": "1.0.0",
        "bundleDependencies": false,
        "bundledDependencies": false,
    }));
    assert!(api::<SilentReporter, Host>(&opts).is_ok());
}

#[test]
fn bundled_dependencies_with_pnp_are_rejected() {
    let (_dir, mut opts) = fixture(&json!({
        "name": "foo",
        "version": "1.0.0",
        "bundledDependencies": [],
    }));
    opts.manifest.node_linker = NodeLinker::Pnp;
    assert!(matches!(
        api::<SilentReporter, Host>(&opts),
        Err(PackError::BundledDependenciesWithPnp {
            field: "bundledDependencies",
            node_linker: "pnp",
        })
    ));
}

#[test]
fn out_template_substitutes_name_and_version_and_directory() {
    let (dir, mut opts) = fixture(&json!({ "name": "@scope/foo", "version": "2.0.0" }));
    opts.output.out = Some("artifacts/%s-%v.tgz".to_string());

    let result = api::<SilentReporter, Host>(&opts).unwrap();

    let expected = dir
        .path()
        .join("artifacts")
        .join("scope-foo-2.0.0.tgz");
    assert!(expected.is_file(), "tarball should land in the templated directory");
    assert_eq!(result.tarball_path, expected.display().to_string());
}

#[test]
fn workspace_license_is_injected_into_a_sub_package() {
    let workspace = tempdir().unwrap();
    std::fs::write(workspace.path().join("LICENSE"), "MIT").unwrap();
    let pkg_dir = workspace
        .path()
        .join("packages")
        .join("foo");
    std::fs::create_dir_all(&pkg_dir).unwrap();
    std::fs::write(
        pkg_dir.join("package.json"),
        serde_json::to_string(&json!({ "name": "foo", "version": "1.0.0" })).unwrap(),
    )
    .unwrap();
    std::fs::write(pkg_dir.join("sublicense.txt"), "this is not a license").unwrap();
    std::fs::write(
        pkg_dir.join("licenseX.json"),
        serde_json::to_string(&json!({ "foo": "content" })).unwrap(),
    )
    .unwrap();

    let opts = PackOptions {
        dir: pkg_dir.clone(),
        workspace_dir: Some(workspace.path().to_path_buf()),
        scripts: crate::PackScripts {
            ignore: true,
            prepared: false,
            unsafe_perm: true,
            user_agent: "pacquet".to_string(),
            extra_bin_paths: Vec::new(),
            extra_env: HashMap::new(),
        },
        manifest: crate::PackManifestOptions {
            catalogs: BTreeMap::new(),
            catalogs_dir: None,
            embed_readme: false,
            node_linker: NodeLinker::Isolated,
            skip_obfuscation: false,
            before_packing_hooks: Vec::new(),
            workspace_packages: None,
            bumped_workspace_packages: None,
        },
        output: crate::PackOutputOptions {
            gzip_level: None,
            dry_run: false,
            base_dir: None,
            destination: None,
            out: None,
            injected_files: Vec::new(),
            locks: None,
        },
    };

    let result = api::<SilentReporter, Host>(&opts).unwrap();
    dbg!(&result.contents);
    assert!(result.contents.contains(&"LICENSE".to_string()));
    assert!(result.contents.contains(&"sublicense.txt".to_string()));
    assert!(result.contents.contains(&"licenseX.json".to_string()));
    let names = tarball_entry_names(&pkg_dir.join("foo-1.0.0.tgz"));
    assert!(names.contains(&"package/LICENSE".to_string()));
    assert!(names.contains(&"package/sublicense.txt".to_string()));
    assert!(names.contains(&"package/licenseX.json".to_string()));
}

/// A symlinked workspace-root `LICENSE` must not be injected: following
/// it would leak the target's bytes (potentially a file outside the
/// workspace) into the published tarball.
#[cfg(unix)]
#[test]
fn symlinked_workspace_license_is_not_injected() {
    let workspace = tempdir().unwrap();
    let secret = tempdir().unwrap();
    std::fs::write(secret.path().join("secret.txt"), "host secret").unwrap();
    std::os::unix::fs::symlink(secret.path().join("secret.txt"), workspace.path().join("LICENSE"))
        .unwrap();
    let pkg_dir = workspace
        .path()
        .join("packages")
        .join("foo");
    std::fs::create_dir_all(&pkg_dir).unwrap();
    std::fs::write(
        pkg_dir.join("package.json"),
        serde_json::to_string(&json!({ "name": "foo", "version": "1.0.0" })).unwrap(),
    )
    .unwrap();

    let opts = PackOptions {
        dir: pkg_dir.clone(),
        workspace_dir: Some(workspace.path().to_path_buf()),
        scripts: crate::PackScripts {
            ignore: true,
            prepared: false,
            unsafe_perm: true,
            user_agent: "pacquet".to_string(),
            extra_bin_paths: Vec::new(),
            extra_env: HashMap::new(),
        },
        manifest: crate::PackManifestOptions {
            catalogs: BTreeMap::new(),
            catalogs_dir: None,
            embed_readme: false,
            node_linker: NodeLinker::Isolated,
            skip_obfuscation: false,
            before_packing_hooks: Vec::new(),
            workspace_packages: None,
            bumped_workspace_packages: None,
        },
        output: crate::PackOutputOptions {
            gzip_level: None,
            dry_run: false,
            base_dir: None,
            destination: None,
            out: None,
            injected_files: Vec::new(),
            locks: None,
        },
    };

    let result = api::<SilentReporter, Host>(&opts).unwrap();
    assert!(!result.contents.contains(&"LICENSE".to_string()));
    let names = tarball_entry_names(&pkg_dir.join("foo-1.0.0.tgz"));
    assert!(!names.contains(&"package/LICENSE".to_string()));
}

#[test]
fn workspace_root_gitignore_excludes_workspace_package_files() {
    let workspace = tempdir().unwrap();
    std::fs::write(workspace.path().join(".gitignore"), "dist/\n").unwrap();
    let pkg_dir = workspace
        .path()
        .join("packages")
        .join("foo");
    std::fs::create_dir_all(&pkg_dir).unwrap();
    std::fs::write(
        pkg_dir.join("package.json"),
        serde_json::to_string(&json!({ "name": "foo", "version": "1.0.0" })).unwrap(),
    )
    .unwrap();
    touch(&pkg_dir, "dist/generated.js", "generated");
    touch(&pkg_dir, "src/index.js", "source");

    let opts = PackOptions {
        dir: pkg_dir.clone(),
        workspace_dir: Some(workspace.path().to_path_buf()),
        scripts: crate::PackScripts {
            ignore: true,
            prepared: false,
            unsafe_perm: true,
            user_agent: "pacquet".to_string(),
            extra_bin_paths: Vec::new(),
            extra_env: HashMap::new(),
        },
        manifest: crate::PackManifestOptions {
            catalogs: BTreeMap::new(),
            catalogs_dir: None,
            embed_readme: false,
            node_linker: NodeLinker::Isolated,
            skip_obfuscation: false,
            before_packing_hooks: Vec::new(),
            workspace_packages: None,
            bumped_workspace_packages: None,
        },
        output: crate::PackOutputOptions {
            gzip_level: None,
            dry_run: false,
            base_dir: None,
            destination: None,
            out: None,
            injected_files: Vec::new(),
            locks: None,
        },
    };

    let result = api::<SilentReporter, Host>(&opts).unwrap();

    assert!(result.contents.contains(&"src/index.js".to_string()));
    assert!(!result.contents.contains(&"dist/generated.js".to_string()));
    let names = tarball_entry_names(&pkg_dir.join("foo-1.0.0.tgz"));
    assert!(names.contains(&"package/src/index.js".to_string()));
    assert!(!names.contains(&"package/dist/generated.js".to_string()));
}

#[test]
fn unrelated_workspace_dir_does_not_apply_workspace_gitignore() {
    let workspace = tempdir().unwrap();
    std::fs::write(workspace.path().join(".gitignore"), "dist/\n").unwrap();
    let (package, mut opts) = fixture(&json!({ "name": "foo", "version": "1.0.0" }));
    touch(package.path(), "dist/generated.js", "generated");
    touch(package.path(), "src/index.js", "source");
    opts.workspace_dir = Some(workspace.path().to_path_buf());

    let result = api::<SilentReporter, Host>(&opts).unwrap();

    assert!(result.contents.contains(&"dist/generated.js".to_string()));
    assert!(result.contents.contains(&"src/index.js".to_string()));
    let names = tarball_entry_names(&package.path().join("foo-1.0.0.tgz"));
    assert!(names.contains(&"package/dist/generated.js".to_string()));
    assert!(names.contains(&"package/src/index.js".to_string()));
}

/// The write-phase DI seam: a fake whose `FsWrite` fails with
/// `PermissionDenied` must surface as `PackError::WriteTarball`. This is
/// the branch a real fixture can't reach portably, justifying the `Sys`
/// generic.
#[test]
fn tarball_write_failure_surfaces_as_write_error() {
    struct DeniedWrite;
    impl FsReadFile for DeniedWrite {
        fn read_file(path: &Path) -> io::Result<Vec<u8>> {
            std::fs::read(path)
        }
    }
    impl FsFileLen for DeniedWrite {
        fn file_len(path: &Path) -> io::Result<u64> {
            std::fs::metadata(path).map(|metadata| metadata.len())
        }
    }
    impl FsCreateDirAll for DeniedWrite {
        fn create_dir_all(_: &Path) -> io::Result<()> {
            Ok(())
        }
    }
    impl FsAtomicWrite for DeniedWrite {
        fn atomic_write(
            _: &Path,
            _: &mut dyn FnMut(&mut dyn std::io::Write) -> io::Result<()>,
        ) -> io::Result<()> {
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "mocked"))
        }
    }
    impl FsIsExecutable for DeniedWrite {
        fn is_executable(path: &Path) -> io::Result<bool> {
            Host::is_executable(path)
        }
    }

    let (_dir, opts) = fixture(&json!({ "name": "foo", "version": "1.0.0" }));
    let err = api::<SilentReporter, DeniedWrite>(&opts).unwrap_err();
    assert!(matches!(err, PackError::WriteTarball { .. }), "got {err:?}");
}

#[test]
fn executable_inspection_failure_surfaces_as_write_error() {
    struct DeniedExecInspection;
    impl FsReadFile for DeniedExecInspection {
        fn read_file(path: &Path) -> io::Result<Vec<u8>> {
            std::fs::read(path)
        }
    }
    impl FsFileLen for DeniedExecInspection {
        fn file_len(path: &Path) -> io::Result<u64> {
            std::fs::metadata(path).map(|metadata| metadata.len())
        }
    }
    impl FsCreateDirAll for DeniedExecInspection {
        fn create_dir_all(path: &Path) -> io::Result<()> {
            std::fs::create_dir_all(path)
        }
    }
    impl FsAtomicWrite for DeniedExecInspection {
        fn atomic_write(
            dest: &Path,
            write_body: &mut dyn FnMut(&mut dyn std::io::Write) -> io::Result<()>,
        ) -> io::Result<()> {
            Host::atomic_write(dest, write_body)
        }
    }
    impl FsIsExecutable for DeniedExecInspection {
        fn is_executable(path: &Path) -> io::Result<bool> {
            if path.ends_with("run.sh") {
                Err(io::Error::new(io::ErrorKind::PermissionDenied, "simulated EACCES"))
            } else {
                Host::is_executable(path)
            }
        }
    }

    let (dir, opts) = fixture(&json!({
        "name": "foo",
        "version": "1.0.0",
        "files": ["scripts/run.sh"],
    }));
    touch(dir.path(), "scripts/run.sh", "#!/bin/sh\necho hi\n");

    let err = api::<SilentReporter, DeniedExecInspection>(&opts).unwrap_err();
    assert!(
        matches!(err, PackError::WriteTarball { ref source, .. } if source.kind() == io::ErrorKind::PermissionDenied),
        "got {err:?}",
    );
}

#[test]
fn host_is_executable_returns_false_for_missing_file() {
    let dir = tempdir().unwrap();
    let missing = dir.path().join("does-not-exist");
    assert!(!Host::is_executable(&missing).unwrap());
}

#[test]
#[cfg(unix)]
fn host_is_executable_propagates_non_not_found_error() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempdir().unwrap();
    let unreadable_dir = dir.path().join("unreadable");
    std::fs::create_dir(&unreadable_dir).unwrap();
    let file = unreadable_dir.join("test.sh");
    std::fs::write(&file, "#!/bin/sh\n").unwrap();

    std::fs::set_permissions(&unreadable_dir, std::fs::Permissions::from_mode(0o000)).unwrap();

    let probe = std::fs::metadata(&file);
    let result = Host::is_executable(&file);

    let _ = std::fs::set_permissions(&unreadable_dir, std::fs::Permissions::from_mode(0o755));

    if probe.is_ok() {
        return;
    }
    assert_eq!(probe.unwrap_err().kind(), io::ErrorKind::PermissionDenied);

    let err = result.unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied, "got {err:?}");
}

#[test]
fn format_pack_output_json_single_vs_multiple() {
    // The two manifests differ by the readme, the way `with_registry_readme`
    // leaves them, so serializing the registry one would be visible here.
    let result = PackResult {
        published_manifest: json!({ "name": "foo", "version": "1.0.0", "readme": "# foo" }),
        packed_manifest: json!({ "name": "foo", "version": "1.0.0" }),
        contents: vec!["package.json".to_string()],
        tarball_path: "foo-1.0.0.tgz".to_string(),
        unpacked_size: 42,
        archive: None,
    };
    let json_single = format_pack_output(&[to_pack_result_json(&result)], true, false);
    let parsed: Value = serde_json::from_str(&json_single).unwrap();
    assert_eq!(parsed["name"], json!("foo"));
    assert_eq!(parsed["filename"], json!("foo-1.0.0.tgz"));
    assert_eq!(parsed["files"], json!([{ "path": "package.json" }]));
    assert_eq!(parsed["manifest"], result.packed_manifest);

    let two = vec![to_pack_result_json(&result), to_pack_result_json(&result)];
    let json_multi = format_pack_output(&two, true, false);
    let parsed_multi: Value = serde_json::from_str(&json_multi).unwrap();
    assert!(parsed_multi.is_array());
}

#[test]
fn out_resolving_to_no_filename_is_rejected() {
    for out in [".", "..", ""] {
        let (_dir, mut opts) = fixture(&json!({ "name": "foo", "version": "1.0.0" }));
        opts.output.out = Some(out.to_string());
        assert!(
            matches!(api::<SilentReporter, Host>(&opts), Err(PackError::InvalidOut { .. })),
            "--out {out:?} should be rejected",
        );
    }
}

#[test]
fn text_output_strips_control_characters_from_paths() {
    // A filename carrying a raw ANSI escape must not reach the terminal
    // verbatim, or it could spoof/obscure the printed output.
    let result = PackResult {
        published_manifest: json!({ "name": "foo", "version": "1.0.0" }),
        packed_manifest: json!({ "name": "foo", "version": "1.0.0" }),
        contents: vec!["evil\u{1b}[2K.js".to_string(), "package.json".into()],
        tarball_path: "foo-1.0.0.tgz".to_string(),
        unpacked_size: 0,
        archive: None,
    };
    let text = format_pack_output(&[to_pack_result_json(&result)], false, false);
    assert!(!text.contains('\u{1b}'), "escape sequence must be stripped: {text:?}");
    assert!(text.contains("evil[2K.js"));
}

#[test]
fn format_pack_output_text_block() {
    let result = PackResult {
        published_manifest: json!({ "name": "foo", "version": "1.0.0" }),
        packed_manifest: json!({ "name": "foo", "version": "1.0.0" }),
        contents: vec!["index.js".to_string(), "package.json".into()],
        tarball_path: "foo-1.0.0.tgz".to_string(),
        unpacked_size: 0,
        archive: None,
    };
    let text = format_pack_output(&[to_pack_result_json(&result)], false, false);
    assert!(text.starts_with("package: foo@1.0.0"));
    assert!(text.contains("Tarball Contents"));
    assert!(text.contains("index.js\npackage.json"));
    assert!(text.contains("Tarball Details"));
    assert!(text.contains("foo-1.0.0.tgz"));
}

/// `pack` runs `prepack`, `prepare`, and `postpack`.
/// Gated to Unix like the executor's other script-running
/// tests, since it shells out through the platform shell.
#[cfg(unix)]
#[test]
fn runs_prepack_prepare_and_postpack() {
    let (dir, mut opts) = fixture(&json!({
        "name": "foo",
        "version": "1.0.0",
        "scripts": {
            "prepack": "touch prepack.ran",
            "prepare": "touch prepare.ran",
            "postpack": "touch postpack.ran",
        },
    }));
    opts.scripts.ignore = false;

    api::<SilentReporter, Host>(&opts).unwrap();

    assert!(
        dir.path()
            .join("foo-1.0.0.tgz")
            .is_file(),
    );
    assert!(dir.path().join("prepack.ran").exists(), "prepack should have run");
    assert!(dir.path().join("prepare.ran").exists(), "prepare should have run");
    assert!(dir.path().join("postpack.ran").exists(), "postpack should have run");
}

/// Regression test for <https://github.com/pnpm/pnpm/issues/12775>: the
/// packed summary (file list and unpacked size) is computed while
/// prepack-generated files still exist on disk, so a `postpack` that
/// cleans them up cannot fail the pack. Unix-gated like the other
/// script-running tests, since it shells out through the platform shell.
#[cfg(unix)]
#[test]
fn includes_prepack_generated_files_removed_by_postpack() {
    let (dir, mut opts) = fixture(&json!({
        "name": "foo",
        "version": "1.0.0",
        "files": ["generated.txt"],
        "scripts": {
            "prepack": "printf 'generated during prepack' > generated.txt",
            "postpack": "rm -f generated.txt",
        },
    }));
    opts.scripts.ignore = false;

    let result = api::<SilentReporter, Host>(&opts).unwrap();

    assert_eq!(result.contents, vec!["generated.txt".to_string(), "package.json".into()]);
    assert!(
        dir.path()
            .join("foo-1.0.0.tgz")
            .is_file(),
    );
    assert!(
        !dir.path()
            .join("generated.txt")
            .exists(),
        "postpack should clean the generated file",
    );

    let names = tarball_entry_names(&dir.path().join("foo-1.0.0.tgz"));
    dbg!(&names);
    assert!(names.contains(&"package/generated.txt".to_string()));
}

/// With scripts enabled but the manifest declaring none of the
/// requested lifecycle scripts (here an empty `prepack`), `script_body`
/// yields `None` and `run_scripts_if_present` returns early, so packing
/// still succeeds without shelling out. A recording reporter pins the
/// "without shelling out" half: were the empty `prepack` executed, the
/// lifecycle runner would emit a `pnpm:lifecycle` event, so asserting
/// none was emitted is what makes this guard `script_body`'s
/// empty-string filter rather than just packing-succeeds.
#[test]
fn pack_succeeds_when_scripts_enabled_but_absent() {
    static EVENTS: Mutex<Vec<LogEvent>> = Mutex::new(Vec::new());
    EVENTS.lock().unwrap().clear();
    struct RecordingReporter;
    impl Reporter for RecordingReporter {
        fn emit(event: &LogEvent) {
            EVENTS
                .lock()
                .unwrap()
                .push(event.clone());
        }
    }

    let (dir, mut opts) = fixture(&json!({
        "name": "foo",
        "version": "1.0.0",
        "scripts": { "prepack": "" },
    }));
    opts.scripts.ignore = false;

    let result = api::<RecordingReporter, Host>(&opts).unwrap();

    assert_eq!(result.tarball_path, "foo-1.0.0.tgz");
    assert!(
        dir.path()
            .join("foo-1.0.0.tgz")
            .is_file(),
    );
    let lifecycle_events = EVENTS
        .lock()
        .unwrap()
        .iter()
        .filter(|event| matches!(event, LogEvent::Lifecycle(_)))
        .count();
    assert_eq!(lifecycle_events, 0, "an empty `prepack` must be skipped, not executed");
}

/// Write a package under `<dir>/node_modules/<name>/` for the bundle
/// tests.
fn install_module(dir: &Path, name: &str, version: &str, extra: &[(&str, &str)]) {
    let module = dir.join("node_modules").join(name);
    std::fs::create_dir_all(&module).unwrap();
    std::fs::write(
        module.join("package.json"),
        serde_json::to_string(&json!({ "name": name, "version": version })).unwrap(),
    )
    .unwrap();
    for (rel, contents) in extra {
        std::fs::write(module.join(rel), contents).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn pack_preserves_internal_symlinks() {
    let (dir, opts) = fixture(&json!({
        "name": "test-pack-symlinks",
        "version": "1.0.0",
        "files": ["real-file.txt", "symlink-file.txt", "sub", "symlink-dir", "symlink-outside"],
    }));
    let root = dir.path();
    touch(root, "real-file.txt", "hello from real file");
    touch(root, "sub/nested.txt", "nested content");

    let outside = tempdir().unwrap();
    touch(outside.path(), "secret.txt", "secret");

    std::os::unix::fs::symlink("real-file.txt", root.join("symlink-file.txt")).unwrap();
    std::os::unix::fs::symlink("sub", root.join("symlink-dir")).unwrap();
    std::os::unix::fs::symlink(outside.path().join("secret.txt"), root.join("symlink-outside"))
        .unwrap();

    let result = api::<SilentReporter, Host>(&opts).unwrap();
    let tarball = dir.path().join(&result.tarball_path);

    let file = std::fs::File::open(&tarball).unwrap();
    let mut archive = tar::Archive::new(GzDecoder::new(file));
    let mut symlink_file_entry = None;
    let mut symlink_dir_entry = None;
    let mut found_outside = false;

    for entry in archive.entries().unwrap() {
        let entry = entry.unwrap();
        let name = entry
            .path()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        if name == "package/symlink-file.txt" {
            symlink_file_entry = Some((
                entry.header().entry_type(),
                entry
                    .link_name()
                    .unwrap()
                    .map(|target_path| target_path.to_string_lossy().into_owned()),
            ));
        } else if name == "package/symlink-dir" {
            symlink_dir_entry = Some((
                entry.header().entry_type(),
                entry
                    .link_name()
                    .unwrap()
                    .map(|target_path| target_path.to_string_lossy().into_owned()),
            ));
        } else if name == "package/symlink-outside" {
            found_outside = true;
        }
    }

    assert_eq!(
        symlink_file_entry,
        Some((tar::EntryType::Symlink, Some("real-file.txt".to_string()))),
    );
    assert_eq!(symlink_dir_entry, Some((tar::EntryType::Symlink, Some("sub".to_string()))));
    assert!(!found_outside, "escaping symlinks must be excluded");
}

mod bundled_dependencies;
mod copying;
mod dotenv;
mod fetched;
mod output;
mod publish_directory;

#[test]
fn bin_with_crlf_shebang_is_rejected() {
    use miette::Diagnostic;
    let (dir, opts) = fixture(&json!({
        "name": "foo",
        "version": "1.0.0",
        "bin": { "foo": "bin/foo.js" }
    }));
    touch(dir.path(), "bin/foo.js", "#!/usr/bin/env node\r\nconsole.log(1);\n");

    let Err(err) = api::<SilentReporter, Host>(&opts) else {
        panic!("expected BinCrlf error");
    };
    assert_eq!(err.code().unwrap().to_string(), "ERR_PNPM_BIN_CRLF");
    let PackError::BinCrlf { path } = err else {
        panic!("expected BinCrlf error");
    };
    assert_eq!(path, "bin/foo.js");
}

#[test]
fn bin_with_lf_shebang_and_crlf_body_is_accepted() {
    let (dir, opts) = fixture(&json!({
        "name": "foo",
        "version": "1.0.0",
        "bin": { "foo": "bin/foo.js" }
    }));
    touch(dir.path(), "bin/foo.js", "#!/usr/bin/env node\nconsole.log(1);\r\n");

    assert!(api::<SilentReporter, Host>(&opts).is_ok());
}

#[test]
fn bin_without_shebang_is_accepted() {
    let (dir, opts) = fixture(&json!({
        "name": "foo",
        "version": "1.0.0",
        "bin": { "foo": "bin/foo.js" }
    }));
    touch(dir.path(), "bin/foo.js", "console.log(1);\r\n");

    assert!(api::<SilentReporter, Host>(&opts).is_ok());
}

#[test]
fn bin_with_bom_and_crlf_shebang_is_rejected() {
    let (dir, opts) = fixture(&json!({
        "name": "foo",
        "version": "1.0.0",
        "bin": "bin/foo.js"
    }));
    touch(dir.path(), "bin/foo.js", "\u{feff}#!/usr/bin/env node\r\nconsole.log(1);\n");

    let Err(PackError::BinCrlf { path }) = api::<SilentReporter, Host>(&opts) else {
        panic!("expected BinCrlf error");
    };
    assert_eq!(path, "bin/foo.js");
}

#[test]
fn excluded_executable_file_with_crlf_shebang_is_accepted() {
    let (dir, opts) = fixture(&json!({
        "name": "foo",
        "version": "1.0.0",
        "files": ["index.js"],
        "publishConfig": { "executableFiles": ["ignored-bin.js"] }
    }));
    touch(dir.path(), "index.js", "console.log(1);\n");
    touch(dir.path(), "ignored-bin.js", "#!/usr/bin/env node\r\nconsole.log(1);\n");

    assert!(api::<SilentReporter, Host>(&opts).is_ok());
}
