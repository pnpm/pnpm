use pnpm_github_releases::Release;
use pnpm_tarball::ArchiveFile;
use pretty_assertions::assert_eq;

use super::{
    ReleaseAssetError,
    ToolNames,
    all_targets,
    asset_with_command,
    release_assets,
};
use crate::asset::{
    Format,
    Source,
};

fn release(tag: &str, names: &[&str]) -> Release {
    let assets: Vec<_> = names
        .iter()
        .map(|name| {
            serde_json::json!({
                "name": name,
                "browser_download_url": format!("https://example.com/{name}"),
            })
        })
        .collect();
    serde_json::from_value(serde_json::json!({"tag_name": tag, "assets": assets})).unwrap()
}

fn tool<'a>(repository: &'a str, command: &'a str) -> ToolNames<'a> {
    ToolNames { repository, command }
}

/// Each target as `<goos>-<goarch>[-<libc>]`, with the asset chosen for it.
fn chosen(release: &Release, tool_names: ToolNames<'_>) -> Vec<(String, String)> {
    release_assets(release, all_targets().map(|target| (target, None)), tool_names)
        .into_iter()
        .map(|found| {
            let (target, asset, _) = found.unwrap();
            let libc = target.libc
                .map(|libc| format!("-{}", libc.as_str()))
                .unwrap_or_default();
            (format!("{}-{}{libc}", target.goos, target.goarch), asset.name.clone())
        })
        .collect()
}

fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
    expected
        .iter()
        .map(|(target, name)| (target.to_string(), name.to_string()))
        .collect()
}

/// The assets of cargo-insta 1.49.0. Linux on arm64 has only a glibc build,
/// so a musl host gets none.
#[test]
fn a_rust_release_is_matched_by_its_target_triples() {
    let release = release(
        "1.49.0",
        &[
            "cargo-insta-aarch64-apple-darwin.tar.xz",
            "cargo-insta-aarch64-apple-darwin.tar.xz.sha256",
            "cargo-insta-aarch64-unknown-linux-gnu.tar.xz",
            "cargo-insta-aarch64-unknown-linux-gnu.tar.xz.sha256",
            "cargo-insta-installer.ps1",
            "cargo-insta-installer.sh",
            "cargo-insta-x86_64-apple-darwin.tar.xz",
            "cargo-insta-x86_64-pc-windows-msvc.zip",
            "cargo-insta-x86_64-pc-windows-msvc.zip.sha256",
            "cargo-insta-x86_64-unknown-linux-gnu.tar.xz",
            "cargo-insta-x86_64-unknown-linux-musl.tar.xz",
            "dist-manifest.json",
            "sha256.sum",
            "source.tar.gz",
        ],
    );
    assert_eq!(
        chosen(&release, tool("insta", "cargo-insta")),
        pairs(&[
            ("linux-amd64", "cargo-insta-x86_64-unknown-linux-musl.tar.xz"),
            ("linux-arm64-glibc", "cargo-insta-aarch64-unknown-linux-gnu.tar.xz"),
            ("darwin-amd64", "cargo-insta-x86_64-apple-darwin.tar.xz"),
            ("darwin-arm64", "cargo-insta-aarch64-apple-darwin.tar.xz"),
            ("windows-amd64", "cargo-insta-x86_64-pc-windows-msvc.zip"),
        ]),
    );
}

/// The assets of wasm-pack 0.15.1. The tool's name holds `wasm`, and an
/// installer program without a system sits beside the archives.
#[test]
fn the_tool_name_is_not_read_for_a_platform() {
    let release = release(
        "v0.15.1",
        &[
            "wasm-pack-init-arm64.exe",
            "wasm-pack-init.exe",
            "wasm-pack-v0.15.1-aarch64-apple-darwin.tar.gz",
            "wasm-pack-v0.15.1-aarch64-pc-windows-msvc.tar.gz",
            "wasm-pack-v0.15.1-aarch64-unknown-linux-musl.tar.gz",
            "wasm-pack-v0.15.1-x86_64-apple-darwin.tar.gz",
            "wasm-pack-v0.15.1-x86_64-pc-windows-msvc.tar.gz",
            "wasm-pack-v0.15.1-x86_64-unknown-linux-musl.tar.gz",
        ],
    );
    assert_eq!(
        chosen(&release, tool("wasm-pack", "wasm-pack")),
        pairs(&[
            ("linux-amd64", "wasm-pack-v0.15.1-x86_64-unknown-linux-musl.tar.gz"),
            ("linux-arm64", "wasm-pack-v0.15.1-aarch64-unknown-linux-musl.tar.gz"),
            ("darwin-amd64", "wasm-pack-v0.15.1-x86_64-apple-darwin.tar.gz"),
            ("darwin-arm64", "wasm-pack-v0.15.1-aarch64-apple-darwin.tar.gz"),
            ("windows-amd64", "wasm-pack-v0.15.1-x86_64-pc-windows-msvc.tar.gz"),
            ("windows-arm64", "wasm-pack-v0.15.1-aarch64-pc-windows-msvc.tar.gz"),
        ]),
    );
}

/// Go release names: programs released on their own, a universal macOS
/// build, and systems pnpm does not lock tools for.
#[test]
fn programs_and_universal_builds_are_matched() {
    let release = release(
        "v1.2.3",
        &[
            "tool_1.2.3_checksums.txt",
            "tool_1.2.3_darwin_all.tar.gz.sbom.json",
            "tool_1.2.3_darwin_all",
            "tool_1.2.3_linux_amd64",
            "tool_1.2.3_linux_arm64",
            "tool_1.2.3_linux_armv7",
            "tool_1.2.3_linux_386",
            "tool_1.2.3_freebsd_amd64",
            "tool_1.2.3_android_arm64",
            "tool_1.2.3_windows_amd64.exe",
            "tool_1.2.3_linux_amd64.deb",
        ],
    );
    assert_eq!(
        chosen(&release, tool("tool", "tool")),
        pairs(&[
            ("linux-amd64", "tool_1.2.3_linux_amd64"),
            ("linux-arm64", "tool_1.2.3_linux_arm64"),
            ("darwin-amd64", "tool_1.2.3_darwin_all"),
            ("darwin-arm64", "tool_1.2.3_darwin_all"),
            ("windows-amd64", "tool_1.2.3_windows_amd64.exe"),
        ]),
    );
}

#[test]
fn a_windows_msvc_build_is_preferred_over_a_gnu_build() {
    let release =
        release("v1", &["tool-x86_64-pc-windows-gnu.zip", "tool-x86_64-pc-windows-msvc.zip"]);
    assert_eq!(
        chosen(&release, tool("tool", "tool")),
        pairs(&[("windows-amd64", "tool-x86_64-pc-windows-msvc.zip",)]),
    );
}

#[test]
fn a_zstd_tar_archive_is_chosen_when_it_is_the_only_one() {
    let release = release("v1", &["tool-linux-amd64.tar.zst", "tool-linux-amd64.tar.zst.sha256"]);
    let linux_amd64 = all_targets().next().unwrap();
    let found = release_assets(&release, [(linux_amd64, None)], tool("tool", "tool"));
    let [Ok((_, asset, format))] = found.as_slice() else { panic!("{found:?}") };
    assert_eq!((asset.name.as_str(), *format), ("tool-linux-amd64.tar.zst", Format::TarZst));
}

/// Each pair would otherwise be ambiguous, or prefer the musl build in
/// zstd to the glibc build pnpm resolved to before.
#[test]
fn a_zstd_tar_archive_is_chosen_only_when_no_other_format_fits() {
    for other in [
        "tool-linux-amd64.tar.gz",
        "tool-linux-amd64.zip",
        "tool-linux-amd64",
        "tool-x86_64-unknown-linux-gnu.tar.gz",
    ] {
        let release = release("v1", &[other, "tool-x86_64-unknown-linux-musl.tar.zst"]);
        let found = chosen(&release, tool("tool", "tool"));
        dbg!(&found);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1, other);
    }
}

/// The other tool's archive fits the platform too, but is not named after
/// the command.
#[test]
fn a_zstd_tar_archive_named_after_the_command_is_chosen_over_another_tool() {
    let release = release("v1", &["first-linux-amd64.tar.gz", "second-linux-amd64.tar.zst"]);
    let found = chosen(&release, tool("tools", "second"));
    dbg!(&found);
    assert_eq!(found, pairs(&[("linux-amd64", "second-linux-amd64.tar.zst")]));
}

#[test]
fn a_declared_zstd_format_takes_the_zstd_tar_archive() {
    let release = release("v1", &["tool-linux-amd64.tar.gz", "tool-linux-amd64.tar.zst"]);
    let linux_amd64 = all_targets().next().unwrap();
    let declared =
        release_assets(&release, [(linux_amd64, Some(Format::TarZst))], tool("tool", "tool"));
    let [Ok((_, asset, _))] = declared.as_slice() else { panic!("{declared:?}") };
    assert_eq!(asset.name, "tool-linux-amd64.tar.zst");
}

#[test]
fn several_equally_good_assets_are_an_error_that_lists_them() {
    let release = release("v1", &["tool-linux-amd64.tar.gz", "tool-linux-amd64.zip"]);
    let linux_amd64 = all_targets().next().unwrap();
    assert_eq!(
        release_assets(&release, [(linux_amd64, None)], tool("tool", "tool")),
        [Err((
            linux_amd64,
            ReleaseAssetError::Ambiguous {
                target: "linux-x64".to_string(),
                candidates: vec![
                    "tool-linux-amd64.tar.gz".to_string(),
                    "tool-linux-amd64.zip".to_string()
                ],
            }
        ))],
    );
}

#[test]
fn a_target_with_a_format_takes_the_asset_in_it() {
    let release = release("v1", &["tool-linux-amd64.tar.gz", "tool-linux-amd64.zip"]);
    let linux_amd64 = all_targets().next().unwrap();
    for (format, name) in
        [(Format::Zip, "tool-linux-amd64.zip"), (Format::TarGz, "tool-linux-amd64.tar.gz")]
    {
        let found = release_assets(&release, [(linux_amd64, Some(format))], tool("tool", "tool"));
        let [Ok((_, asset, found_format))] = found.as_slice() else {
            panic!("one asset is in the format: {found:?}");
        };
        assert_eq!((asset.name.as_str(), *found_format), (name, format));
    }
}

/// The name's own extension is then no reason to read the asset otherwise.
#[test]
fn a_target_with_a_format_no_asset_is_named_in_reads_its_asset_in_it() {
    let release = release("v1", &["tool-linux-amd64.gz"]);
    let linux_amd64 = all_targets().next().unwrap();
    let found = release_assets(&release, [(linux_amd64, Some(Format::File))], tool("tool", "tool"));
    let [Ok((_, asset, format))] = found.as_slice() else {
        panic!("the asset is found by name: {found:?}");
    };
    assert_eq!((asset.name.as_str(), *format), ("tool-linux-amd64.gz", Format::File));
}

fn file(path: &str, executable: bool) -> ArchiveFile {
    ArchiveFile { path: path.to_string(), executable }
}

fn command_path(
    goos: &str,
    format: Format,
    files: &[ArchiveFile],
) -> Result<String, ReleaseAssetError> {
    let release = release("v1", &["tool.tar.gz"]);
    let target = all_targets()
        .find(|target| target.goos == goos)
        .unwrap();
    let asset = asset_with_command((&target, &release.assets[0], format), "tool", files)?;
    assert_eq!(asset.source, Source::ReleaseAsset("tool.tar.gz".to_string()));
    Ok(asset.commands["tool"].clone())
}

#[test]
fn the_command_is_the_program_named_after_it_or_the_only_program() {
    let files = [file("README.md", false), file("bin/tool", true), file("bin/helper", true)];
    assert_eq!(command_path("linux", Format::TarGz, &files).unwrap(), "bin/tool");
    let files = [file("README.md", false), file("dir/other-name", true)];
    assert_eq!(command_path("darwin", Format::TarXz, &files).unwrap(), "dir/other-name");
    let files = [file("dir/Tool.EXE", false), file("dir/README.md", false)];
    assert_eq!(command_path("windows", Format::Zip, &files).unwrap(), "dir/Tool.EXE");
    let files = [file("a", true), file("b", true)];
    assert_eq!(
        command_path("linux", Format::TarGz, &files),
        Err(ReleaseAssetError::NoCommand {
            asset: "tool.tar.gz".to_string(),
            command: "tool".to_string(),
            programs: "a, b".to_string(),
        }),
    );
}

#[test]
fn a_program_released_on_its_own_is_stored_under_the_command_name() {
    assert_eq!(command_path("linux", Format::File, &[]).unwrap(), "tool");
    assert_eq!(command_path("windows", Format::Gz, &[]).unwrap(), "tool.exe");
}

/// A tool name is removed only as a whole word: the alias `x` leaves
/// `linux` and `x86_64` intact, and `wasm-pack` is removed before `pack`.
#[test]
fn a_tool_name_is_removed_only_as_a_whole_word() {
    let short = release("v1", &["x-linux-x86_64.tar.gz"]);
    assert_eq!(chosen(&short, tool("x", "x")), pairs(&[("linux-amd64", "x-linux-x86_64.tar.gz")]));
    let overlapping = release("v1", &["wasm-pack-linux-x86_64.tar.gz"]);
    assert_eq!(
        chosen(&overlapping, tool("pack", "wasm-pack")),
        pairs(&[("linux-amd64", "wasm-pack-linux-x86_64.tar.gz")]),
    );
}

#[test]
fn an_installer_program_is_not_the_tool() {
    let release = release("v1", &["tool-windows-amd64.zip", "tool-windows-amd64-setup.exe"]);
    assert_eq!(
        chosen(&release, tool("tool", "tool")),
        pairs(&[("windows-amd64", "tool-windows-amd64.zip")]),
    );
}

#[test]
fn a_file_named_after_the_command_is_taken_only_when_no_program_is_marked() {
    let files = [file("completions/tool", false), file("bin/actual", true)];
    assert_eq!(command_path("linux", Format::TarGz, &files).unwrap(), "bin/actual");
    let files = [file("README.md", false), file("dir/tool", false)];
    assert_eq!(command_path("linux", Format::Zip, &files).unwrap(), "dir/tool");
}

/// A universal macOS build says so, or names both architectures. One that
/// also names an architecture pnpm does not lock is not matched.
#[test]
fn a_universal_build_names_no_other_architecture() {
    let both = release("v1", &["tool-darwin-amd64-arm64.tar.gz"]);
    assert_eq!(
        chosen(&both, tool("tool", "tool")),
        pairs(&[
            ("darwin-amd64", "tool-darwin-amd64-arm64.tar.gz"),
            ("darwin-arm64", "tool-darwin-amd64-arm64.tar.gz"),
        ]),
    );
    let other = release("v1", &["tool-darwin-universal-armv7.tar.gz"]);
    assert_eq!(chosen(&other, tool("tool", "tool")), []);
}

/// The assets of dylint 6.3.0, which releases two tools side by side.
#[test]
fn of_several_tools_the_asset_named_after_the_command_is_chosen() {
    let release = release(
        "v6.3.0",
        &[
            "cargo-dylint-aarch64-apple-darwin-v6.3.0.tar.gz",
            "cargo-dylint-x86_64-unknown-linux-gnu-v6.3.0.tar.gz",
            "cargo-dylint-x86_64-unknown-linux-gnu-v6.3.0.tar.gz.sha256",
            "dylint-link-aarch64-apple-darwin-v6.3.0.tar.gz",
            "dylint-link-x86_64-unknown-linux-gnu-v6.3.0.tar.gz",
        ],
    );
    for command in ["cargo-dylint", "dylint-link"] {
        assert_eq!(
            chosen(&release, tool("dylint", command)),
            pairs(&[
                ("linux-amd64-glibc", &format!("{command}-x86_64-unknown-linux-gnu-v6.3.0.tar.gz")),
                ("darwin-arm64", &format!("{command}-aarch64-apple-darwin-v6.3.0.tar.gz")),
            ]),
        );
    }
    let linux_amd64 = all_targets().next().unwrap();
    let found = release_assets(&release, [(linux_amd64, None)], tool("dylint", "dylint"));
    let [Err((_, ReleaseAssetError::Ambiguous { candidates, .. }))] = found.as_slice() else {
        panic!("no tool is named dylint, so its assets are ambiguous: {found:?}");
    };
    assert_eq!(candidates.len(), 2);
}

/// The musl build of another tool is not preferred over the command's glibc
/// build.
#[test]
fn the_name_of_the_command_comes_before_the_c_library() {
    let release = release(
        "v1",
        &["first-x86_64-unknown-linux-musl.tar.gz", "second-x86_64-unknown-linux-gnu.tar.gz"],
    );
    assert_eq!(
        chosen(&release, tool("repo", "second")),
        pairs(&[("linux-amd64-glibc", "second-x86_64-unknown-linux-gnu.tar.gz")]),
    );
}

#[test]
fn a_word_that_starts_with_gnu_may_name_another_tool() {
    let release =
        release("v1", &["tool-linux-amd64-gnu.tar.gz", "tool-gnuplot-linux-amd64-musl.tar.gz"]);
    assert_eq!(
        chosen(&release, tool("repo", "tool")),
        pairs(&[("linux-amd64-glibc", "tool-linux-amd64-gnu.tar.gz")]),
    );
}

#[test]
fn a_word_that_starts_with_gnu_says_no_c_library() {
    let release = release("v1", &["repo-gnuplot-linux-amd64.tar.gz"]);
    assert_eq!(
        chosen(&release, tool("repo", "repo")),
        pairs(&[("linux-amd64", "repo-gnuplot-linux-amd64.tar.gz")]),
    );
}
