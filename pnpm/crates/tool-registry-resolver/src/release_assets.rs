//! The downloads of a `gh-release:` tool. No registry entry names them, so
//! they are found by the names of its release assets and the files of its
//! archives, except for what `ghReleaseTools` names.

pub use described::{
    asset_with_commands,
    assets_for,
    lists_commands,
};

use std::collections::BTreeMap;

use derive_more::{
    Display,
    Error,
};
use pnpm_github_releases::{
    Release,
    ReleaseAsset,
};
use pnpm_tarball::ArchiveFile;

use crate::{
    asset::{
        Asset,
        AssetError,
        Format,
        Source,
        format_of_name,
        has_extension,
    },
    platform::{
        Libc,
        PLATFORMS,
        Target,
    },
};

mod described;
#[cfg(test)]
mod tests;

/// Why a release's assets do not give a tool's downloads.
#[derive(Debug, Display, Error, Clone, PartialEq, Eq)]
pub enum ReleaseAssetError {
    #[display("several assets match {target}: {}", candidates.join(", "))]
    Ambiguous {
        target: String,
        #[error(not(source))]
        candidates: Vec<String>,
    },
    /// `programs` lists the programs of the archive, which are not one.
    #[display("{asset} holds no program named {command}, and its programs are: {programs}")]
    NoCommand {
        asset: String,
        command: String,
        #[error(not(source))]
        programs: String,
    },
    #[display("the release has no asset named {asset}, which ghReleaseTools names for {target}")]
    MissingAsset { target: String, asset: String },
    #[display("ghReleaseTools cannot be applied to {target}: {reason}")]
    Entry {
        target: String,
        #[error(source)]
        reason: AssetError,
    },
}

/// The platform an asset name says it is built for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct NamedPlatform {
    goos: &'static str,
    goarchs: Vec<&'static str>,
    libc: Option<Libc>,
    /// A name that says `msvc` or `gnu` on Windows, or a universal macOS build.
    is_fallback: bool,
}

const LINUX: [&str; 1] = ["linux"];
const DARWIN: [&str; 4] = ["darwin", "apple", "macos", "osx"];
const WINDOWS: [&str; 7] = ["windows", "win", "win32", "win64", "msvc", "mingw", "mingw64"];
/// Systems whose names also hold a token of a system pnpm locks a tool for:
/// `aarch64-linux-android`.
const OTHER_SYSTEMS: [&str; 13] = [
    "aix",
    "android",
    "freebsd",
    "netbsd",
    "openbsd",
    "dragonfly",
    "illumos",
    "plan9",
    "solaris",
    "ios",
    "wasm",
    "wasi",
    "emscripten",
];
/// Words of a release's installer programs, which are not the tool.
const INSTALLERS: [&str; 2] = ["setup", "installer"];
const GNU_ABIS: [&str; 9] = [
    "gnu",
    "gnueabi",
    "gnueabihf",
    "gnuabi64",
    "gnuabin32",
    "gnuilp32",
    "gnullvm",
    "gnuspe",
    "gnux32",
];
/// Words of a release's source archives.
const SOURCES: [&str; 3] = ["source", "sources", "src"];
const AMD64: [&str; 2] = ["amd64", "x64"];
const ARM64: [&str; 2] = ["arm64", "aarch64"];
const UNIVERSAL: [&str; 3] = ["universal", "universal2", "all"];
const OTHER_ARCHITECTURES: [&str; 15] = [
    "x86",
    "i386",
    "i586",
    "i686",
    "386",
    "arm",
    "armv5",
    "armv6",
    "armv7",
    "armv7l",
    "armhf",
    "riscv64",
    "s390x",
    "ppc64le",
    "loongarch64",
];

/// The asset of `release` for each of `targets`, or why a target has no one
/// asset. A target no asset is built for is left out. On Linux a musl build
/// is preferred, since it runs on any C library.
///
/// A target with a format takes an asset whose name gives it that format
/// when one does, and the asset chosen for it is read in that format.
///
/// When some assets are named after the command, only they are matched, so
/// each tool of a release that holds several is found by its own name.
pub fn release_assets<'a>(
    release: &'a Release,
    targets: impl IntoIterator<Item = (Target, Option<Format>)>,
    tool_names: ToolNames<'_>,
) -> Vec<Result<MatchedAsset<'a>, (Target, ReleaseAssetError)>> {
    let mut programs: Vec<(&'a ReleaseAsset, Format)> = release.assets
        .iter()
        .filter_map(|asset| Some((asset, program_format(&asset.name, &release.tag)?)))
        .collect();
    let is_named_after_command = |(asset, _): &(&ReleaseAsset, Format)| {
        is_named_after(&asset.name, tool_names.command) && is_build(&asset.name, tool_names)
    };
    if programs.iter().any(is_named_after_command) {
        programs.retain(is_named_after_command);
    }
    let named: Vec<NamedAsset<'a>> = programs
        .into_iter()
        .filter_map(|(asset, format)| {
            Some((asset, format, named_platform(&asset.name, tool_names)?))
        })
        .collect();
    targets
        .into_iter()
        .filter_map(|(target, format)| asset_for_target(&named, target, format))
        .collect()
}

/// The names a release asset may hold besides its platform. They are not
/// read for a platform: `wasm-pack` names no WebAssembly build.
#[derive(Debug, Clone, Copy)]
pub struct ToolNames<'a> {
    /// The repository's name, without its owner.
    pub repository: &'a str,
    pub command: &'a str,
}

impl<'a> ToolNames<'a> {
    /// The names of the command `command` of the repository `name`,
    /// `<owner>/<repository>`.
    #[must_use]
    pub fn of(name: &'a str, command: &'a str) -> Self {
        let repository = name.rsplit('/').next().unwrap_or(name);
        Self { repository, command }
    }
}

/// Whether `name` starts with the words of `command`, followed by a
/// platform or a version. `dylint-link-x86_64-unknown-linux-gnu.tar.gz` is
/// named after `dylint-link`, not after `dylint`.
fn is_named_after(name: &str, command: &str) -> bool {
    let (name, command) = (name.to_ascii_lowercase(), command.to_ascii_lowercase());
    let (Tokens(name), Tokens(command)) = (Tokens::of(&name), Tokens::of(&command));
    !command.is_empty()
        && name
            .strip_prefix(command.as_slice())
            .and_then(|rest| rest.first())
            .is_some_and(|word| !is_name_word(word))
}

/// Whether `name` is a build of the tool for a system, one pnpm locks tools
/// for or not. A source archive or an installer is not one.
fn is_build(name: &str, tool_names: ToolNames<'_>) -> bool {
    let text = platform_text(name, tool_names);
    let tokens = Tokens::of(&text);
    !tokens.has_any(&INSTALLERS)
        && !tokens.has_any(&SOURCES)
        && [&LINUX[..], &DARWIN, &WINDOWS, &OTHER_SYSTEMS]
            .iter()
            .any(|systems| tokens.has_any(systems))
}

/// Whether `token` may be a word of a tool's name: not a version, a
/// system, an architecture, or a C library.
fn is_name_word(token: &str) -> bool {
    let starts_with_digit =
        |text: &str| text.starts_with(|character: char| character.is_ascii_digit());
    let is_version =
        starts_with_digit(token) || token.strip_prefix('v').is_some_and(starts_with_digit);
    let platform_words: [&[&str]; 8] = [
        &LINUX,
        &DARWIN,
        &WINDOWS,
        &OTHER_SYSTEMS,
        &AMD64,
        &ARM64,
        &UNIVERSAL,
        &OTHER_ARCHITECTURES,
    ];
    !is_version
        && libc_of_word(token).is_none()
        && !platform_words
            .iter()
            .any(|words| words.contains(&token))
}

/// A platform, the release asset built for it, and the asset's format.
pub type MatchedAsset<'a> = (Target, &'a ReleaseAsset, Format);

fn platform_name(target: &Target) -> String {
    format!("{}-{}", target.os(), target.cpu())
}

type NamedAsset<'a> = (&'a ReleaseAsset, Format, NamedPlatform);

fn asset_for_target<'a>(
    named: &[NamedAsset<'a>],
    target: Target,
    declared: Option<Format>,
) -> Option<Result<MatchedAsset<'a>, (Target, ReleaseAssetError)>> {
    let matching: Vec<&NamedAsset<'a>> = named
        .iter()
        .filter(|(_, _, platform)| {
            platform.goos == target.goos && platform.goarchs.contains(&target.goarch)
        })
        .collect();
    let matching = in_format(matching, declared);
    let best = matching
        .iter()
        .map(|(_, _, platform)| preference(platform))
        .min()?;
    let preferred: Vec<&NamedAsset<'a>> = matching
        .into_iter()
        .filter(|(_, _, platform)| preference(platform) == best)
        .collect();
    let [(asset, format, platform)] = preferred.as_slice() else {
        let error = ReleaseAssetError::Ambiguous {
            target: platform_name(&target),
            candidates: preferred
                .iter()
                .map(|(asset, _, _)| asset.name.clone())
                .collect(),
        };
        return Some(Err((target, error)));
    };
    let libc =
        (target.goos == "linux" && platform.libc == Some(Libc::Glibc)).then_some(Libc::Glibc);
    Some(Ok((Target { libc, ..target }, *asset, declared.unwrap_or(*format))))
}

/// The assets of `matching` whose names give them the `declared` format, or
/// all of them when none does: the one chosen is then read in that format.
fn in_format<'n, 'a>(
    matching: Vec<&'n NamedAsset<'a>>,
    declared: Option<Format>,
) -> Vec<&'n NamedAsset<'a>> {
    let named_so: Vec<&NamedAsset<'a>> = matching
        .iter()
        .copied()
        .filter(|(_, format, _)| Some(*format) == declared)
        .collect();
    if named_so.is_empty() { matching } else { named_so }
}

/// Every platform pnpm locks a tool for, each once: the C library of a Linux
/// target is read from the asset chosen for it.
pub fn all_targets() -> impl Iterator<Item = Target> {
    PLATFORMS
        .into_iter()
        .map(|(goos, goarch)| Target { goos, goarch, libc: None })
}

/// The format of an asset that can hold the tool's program, or `None` for
/// any other file of a release: a checksum, a signature, a package for a
/// system installer.
fn program_format(name: &str, tag: &str) -> Option<Format> {
    let format = format_of_name(name).ok()?;
    let is_program = format != Format::File
        || name.to_ascii_lowercase().ends_with(".exe")
        || !has_extension(name, tag);
    is_program.then_some(format)
}

/// Lower is preferred. A Linux musl build runs on glibc too, and a build
/// for one architecture is preferred over a universal one.
fn preference(platform: &NamedPlatform) -> u8 {
    match (platform.goos, platform.libc) {
        ("linux", Some(Libc::Musl)) => 0,
        ("linux", None) => 1,
        ("linux", Some(Libc::Glibc)) => 2,
        _ => u8::from(platform.is_fallback),
    }
}

fn named_platform(name: &str, tool_names: ToolNames<'_>) -> Option<NamedPlatform> {
    let text = platform_text(name, tool_names);
    let tokens = Tokens::of(&text);
    if tokens.has_any(&INSTALLERS) {
        return None;
    }
    let goos = tokens.system()?;
    let goarchs = tokens.architectures(goos)?;
    let is_universal = goarchs.len() > 1;
    let libc = tokens.libc();
    let is_fallback = is_universal || (goos == "windows" && libc == Some(Libc::Glibc));
    Some(NamedPlatform { goos, goarchs, libc, is_fallback })
}

/// The lowercase name without the tool's names, with `x86_64` spelled as
/// one token. A tool name is removed only where delimiters surround it, and
/// the longest first, so `x` leaves `linux` whole and `wasm-pack` goes
/// before `pack`.
fn platform_text(name: &str, tool_names: ToolNames<'_>) -> String {
    let mut tool_names: Vec<String> = [tool_names.repository, tool_names.command]
        .iter()
        .filter(|tool_name| !tool_name.is_empty())
        .map(|tool_name| tool_name.to_ascii_lowercase())
        .collect();
    tool_names.sort_by_key(|tool_name| std::cmp::Reverse(tool_name.len()));
    let mut text = name.to_ascii_lowercase();
    for tool_name in &tool_names {
        text = without_word(&text, tool_name);
    }
    text.replace("x86_64", "amd64").replace("x86-64", "amd64")
}

/// `text` with each occurrence of `word` that no letter or digit adjoins
/// replaced by a delimiter.
fn without_word(text: &str, word: &str) -> String {
    let is_boundary = |character: Option<char>| {
        character.is_none_or(|character| !character.is_ascii_alphanumeric())
    };
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(word) {
        let end = start + word.len();
        let before = rest[..start].chars().next_back();
        let after = rest[end..].chars().next();
        result.push_str(&rest[..start]);
        result.push_str(if is_boundary(before) && is_boundary(after) { "-" } else { word });
        rest = &rest[end..];
    }
    result.push_str(rest);
    result
}

struct Tokens<'a>(Vec<&'a str>);

impl<'a> Tokens<'a> {
    /// The words of `text`, which is a [`platform_text`].
    fn of(text: &'a str) -> Self {
        Tokens(
            text.split(|character: char| !character.is_ascii_alphanumeric())
                .filter(|token| !token.is_empty())
                .collect(),
        )
    }
}

impl Tokens<'_> {
    fn has_any(&self, names: &[&str]) -> bool {
        self.0
            .iter()
            .any(|token| names.contains(token))
    }

    /// The one system pnpm locks tools for that the name says.
    fn system(&self) -> Option<&'static str> {
        if self.has_any(&OTHER_SYSTEMS) {
            return None;
        }
        let systems: Vec<&'static str> =
            [("linux", &LINUX[..]), ("darwin", &DARWIN), ("windows", &WINDOWS)]
                .into_iter()
                .filter(|(_, names)| self.has_any(names))
                .map(|(goos, _)| goos)
                .collect();
        match systems.as_slice() {
            [goos] => Some(goos),
            _ => None,
        }
    }

    /// The architectures a build for `goos` runs on: one, or both for a
    /// universal macOS build.
    fn architectures(&self, goos: &str) -> Option<Vec<&'static str>> {
        let goarchs: Vec<&'static str> = [("amd64", &AMD64), ("arm64", &ARM64)]
            .into_iter()
            .filter(|(_, names)| self.has_any(&names[..]))
            .map(|(goarch, _)| goarch)
            .collect();
        if self.has_any(&OTHER_ARCHITECTURES) {
            return None;
        }
        match goarchs.as_slice() {
            [_] => Some(goarchs),
            [_, _] if goos == "darwin" => Some(goarchs),
            [] if goos == "darwin" && self.has_any(&UNIVERSAL) => Some(vec!["amd64", "arm64"]),
            _ => None,
        }
    }

    fn libc(&self) -> Option<Libc> {
        let libcs: Vec<Libc> = self.0
            .iter()
            .filter_map(|token| libc_of_word(token))
            .collect();
        if libcs.contains(&Libc::Musl) { Some(Libc::Musl) } else { libcs.first().copied() }
    }
}

/// The C library a word of an asset name says: `musl`, `glibc`, or a GNU
/// ABI of a target triple. `gnuplot` says none.
fn libc_of_word(token: &str) -> Option<Libc> {
    match token {
        "musl" => Some(Libc::Musl),
        "glibc" => Some(Libc::Glibc),
        _ if GNU_ABIS.contains(&token) => Some(Libc::Glibc),
        _ => None,
    }
}

/// The download of `asset` for `target`, whose command `command` is the
/// program in `files`, the files of the archive. A program released on its
/// own is stored under the command's name.
fn asset_with_command(
    (target, asset, format): (&Target, &ReleaseAsset, Format),
    command: &str,
    files: &[ArchiveFile],
) -> Result<Asset, ReleaseAssetError> {
    let is_windows = target.goos == "windows";
    let path = match format {
        Format::File | Format::Gz if is_windows => format!("{command}.exe"),
        Format::File | Format::Gz => command.to_string(),
        Format::TarGz | Format::TarXz | Format::Zip => program_path(files, command, is_windows)
            .map_err(|programs| ReleaseAssetError::NoCommand {
                asset: asset.name.clone(),
                command: command.to_string(),
                programs: if programs.is_empty() {
                    "none".to_string()
                } else {
                    programs.join(", ")
                },
            })?,
    };
    Ok(Asset {
        source: Source::ReleaseAsset(asset.name.clone()),
        format,
        commands: BTreeMap::from([(command.to_string(), path)]),
    })
}

/// The path of the program named `command`, or else of the only program
/// in `files`. The programs are returned when neither is found.
fn program_path(
    files: &[ArchiveFile],
    command: &str,
    is_windows: bool,
) -> Result<String, Vec<String>> {
    let file_name = |file: &&ArchiveFile| {
        file.path
            .rsplit('/')
            .next()
            .unwrap_or(&file.path)
            .to_ascii_lowercase()
    };
    let is_program = |file: &&ArchiveFile| {
        if is_windows { file_name(file).ends_with(".exe") } else { file.executable }
    };
    let wanted = if is_windows { format!("{command}.exe") } else { command.to_string() };
    let is_named = |file: &&ArchiveFile| file_name(file) == wanted.to_ascii_lowercase();
    let programs: Vec<&ArchiveFile> = files
        .iter()
        .filter(is_program)
        .collect();
    let named_programs: Vec<&ArchiveFile> = programs
        .iter()
        .copied()
        .filter(is_named)
        .collect();
    // An archive made on Windows marks no file as a program, so a file named
    // after the command is taken when nothing is marked.
    let named_files: Vec<&ArchiveFile> = files.iter().filter(is_named).collect();
    match (named_programs.as_slice(), programs.as_slice(), named_files.as_slice()) {
        ([file], _, _) | ([], [file], _) | ([], [], [file]) => Ok(file.path.clone()),
        (_, programs, _) => Err(programs
            .iter()
            .map(|file| file.path.clone())
            .collect()),
    }
}
