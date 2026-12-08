//! What a tool downloads on one platform, and the commands in it.

use std::collections::BTreeMap;

use derive_more::{
    Display,
    Error,
};

use crate::{
    entry::Entry,
    expression::VersionContext,
    platform::Target,
    template::{
        Fields,
        TemplateError,
        render,
    },
};

/// Why a version of a tool has no download for a platform that its entry
/// lists.
#[derive(Debug, Display, Error, Clone, PartialEq, Eq)]
pub enum AssetError {
    /// The entry installs by compiling, or from a source pnpm does not read.
    #[display("tools of type {_0} are not supported")]
    UnsupportedType(#[error(not(source))] String),
    /// The archive is in a format pnpm does not unpack.
    #[display("the {_0} archive format is not supported")]
    UnsupportedFormat(#[error(not(source))] String),
    /// The entry says this version cannot be installed.
    NotInstallable(#[error(not(source))] String),
    Template(#[error(source)] TemplateError),
}

/// How pnpm unpacks a download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// A gzip-compressed tar archive.
    TarGz,
    /// An xz-compressed tar archive.
    TarXz,
    /// A zstd-compressed tar archive.
    TarZst,
    Zip,
    /// The download is the program.
    File,
    /// The download is the program compressed with gzip.
    Gz,
}

/// Where a download comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// An asset of the version's GitHub release, by file name.
    ReleaseAsset(String),
    Url(String),
}

/// One platform's download of one version of a tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub source: Source,
    pub format: Format,
    /// Each command and the path of its program in the unpacked download.
    pub commands: BTreeMap<String, String>,
}

impl Asset {
    /// The name of the downloaded file: the release asset's name, or the
    /// last segment of the URL's path.
    #[must_use]
    pub fn file_name(&self) -> &str {
        match &self.source {
            Source::ReleaseAsset(name) => name,
            Source::Url(url) => {
                let path = url
                    .split(['?', '#'])
                    .next()
                    .unwrap_or(url);
                path.rsplit('/').next().unwrap_or(path)
            }
        }
    }
}

/// The download of `entry` for `target`, or `None` when the entry does not
/// list the target. `entry` holds the fields of one version on `target`.
pub fn asset_for(
    entry: &Entry,
    target: &Target,
    context: VersionContext<'_>,
) -> Result<Option<Asset>, AssetError> {
    if !target.is_supported_by(entry) {
        return Ok(None);
    }
    if entry.flag("no_asset") || entry.text("error_message").is_some() {
        let message = entry.text("error_message").unwrap_or("this version has no download");
        return Err(AssetError::NotInstallable(message.trim().to_string()));
    }
    let fields = asset_fields(entry, target, context);
    let (source, file_name) = source_of(entry, target, &fields)?;
    let format = format_of(entry, &file_name)?;
    let commands = commands_of(entry, target, (&file_name, format), fields)?;
    Ok(Some(Asset { source, format, commands }))
}

fn asset_fields<'a>(entry: &Entry, target: &Target, context: VersionContext<'a>) -> Fields<'a> {
    let replaced = |name: &str| {
        let replacement = entry
            .value("replacements")
            .and_then(|map| map.get(name));
        replacement
            .and_then(serde_json::Value::as_str)
            .unwrap_or(name)
            .to_string()
    };
    Fields::from([
        ("Version", context.version.to_string()),
        ("SemVer", context.semver.to_string()),
        ("GOOS", target.goos.to_string()),
        ("GOARCH", target.goarch.to_string()),
        ("OS", replaced(target.goos)),
        ("Arch", replaced(target.asset_goarch(entry))),
        (
            "Format",
            entry
                .text("format")
                .unwrap_or_default()
                .to_string(),
        ),
    ])
}

/// The download's source and its file name.
fn source_of(
    entry: &Entry,
    target: &Target,
    fields: &Fields<'_>,
) -> Result<(Source, String), AssetError> {
    let template = |field: &str| {
        render(entry.text(field).unwrap_or_default(), fields).map_err(AssetError::Template)
    };
    match entry.text("type").unwrap_or_default() {
        "github_release" => {
            let name = with_format_extension(template("asset")?, entry);
            let name = with_windows_extension(name, entry, (target, &fields["Version"]));
            Ok((Source::ReleaseAsset(name.clone()), name))
        }
        "http" => {
            let url = template("url")?;
            if !url.starts_with("https://") {
                return Err(AssetError::NotInstallable(format!("{url} is not an HTTPS URL")));
            }
            let path = url
                .split(['?', '#'])
                .next()
                .unwrap_or_default();
            let name = path
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_string();
            Ok((Source::Url(url), name))
        }
        other => Err(AssetError::UnsupportedType(other.to_string())),
    }
}

/// The registry leaves the archive extension out of a name whose `format`
/// gives it.
fn with_format_extension(name: String, entry: &Entry) -> String {
    let appends = entry.value("append_ext").and_then(serde_json::Value::as_bool);
    let has_extension = |name: &str| {
        ARCHIVE_SUFFIXES
            .iter()
            .any(|suffix| name.ends_with(suffix))
    };
    match entry.text("format") {
        Some(format)
            if appends.unwrap_or(true)
                && format != "raw"
                && !has_extension(&name)
                && !name.ends_with(&format!(".{format}")) =>
        {
            format!("{name}.{format}")
        }
        _ => name,
    }
}

/// On Windows the registry leaves `.exe` out of the name of a program that
/// is released on its own.
fn with_windows_extension(
    name: String,
    entry: &Entry,
    (target, version): (&Target, &str),
) -> String {
    let completes = entry.value("complete_windows_ext").and_then(serde_json::Value::as_bool);
    let is_program = name.ends_with(".exe") || name.ends_with(".jar");
    if target.goos != "windows" || !completes.unwrap_or(true) || is_program {
        return name;
    }
    let is_bare = match entry.text("format") {
        Some("raw") => true,
        Some(_) => false,
        None => !has_extension(&name, version),
    };
    if is_bare { format!("{name}.exe") } else { name }
}

/// Whether a dot is left in the file name once the version is taken out of
/// it: the dots of `tool-1.2.3-windows-amd64` are not an extension.
pub(crate) fn has_extension(path: &str, version: &str) -> bool {
    let version = version.strip_prefix('v').unwrap_or(version);
    let file_name = path
        .rsplit('/')
        .next()
        .unwrap_or_default();
    let without_version =
        if version.is_empty() { file_name.to_string() } else { file_name.replace(version, "") };
    without_version.contains('.')
}

const TAR_GZ_SUFFIXES: [&str; 2] = [".tar.gz", ".tgz"];
const TAR_XZ_SUFFIXES: [&str; 2] = [".tar.xz", ".txz"];
const TAR_ZST_SUFFIX: &str = ".tar.zst";
/// The extensions a download's format is read from.
const ARCHIVE_SUFFIXES: [&str; 25] = [
    ".tar.br", ".tar.bz2", ".tar.gz", ".tar.lz4", ".tar.sz", ".tar.xz", ".tbr", ".tbz", ".tbz2",
    ".tgz", ".tlz4", ".tsz", ".txz", ".tar.zst", ".zip", ".gz", ".bz2", ".lz4", ".sz", ".xz",
    ".zst", ".dmg", ".pkg", ".rar", ".tar",
];
const UNSUPPORTED_SUFFIXES: [&str; 8] =
    [".tar.bz2", ".tbz2", ".tbz", ".tar", ".xz", ".bz2", ".zst", ".dmg"];

pub(crate) fn format_of(entry: &Entry, file_name: &str) -> Result<Format, AssetError> {
    let unsupported = |format: &str| Err(AssetError::UnsupportedFormat(format.to_string()));
    match entry.text("format") {
        Some("tar.gz" | "tgz") => Ok(Format::TarGz),
        Some("tar.xz" | "txz") => Ok(Format::TarXz),
        Some("tar.zst") => Ok(Format::TarZst),
        Some("zip") => Ok(Format::Zip),
        Some("raw") => Ok(Format::File),
        Some("gz") => Ok(Format::Gz),
        Some(other) => unsupported(other),
        None => format_of_name(file_name),
    }
}

/// The format a download's file name gives it. A name without an archive
/// extension is the program.
pub(crate) fn format_of_name(file_name: &str) -> Result<Format, AssetError> {
    let has_suffix = |suffixes: &[&str]| {
        suffixes
            .iter()
            .any(|suffix| file_name.ends_with(suffix))
    };
    if has_suffix(&TAR_GZ_SUFFIXES) {
        return Ok(Format::TarGz);
    }
    if has_suffix(&TAR_XZ_SUFFIXES) {
        return Ok(Format::TarXz);
    }
    if file_name.ends_with(TAR_ZST_SUFFIX) {
        return Ok(Format::TarZst);
    }
    if file_name.ends_with(".zip") {
        return Ok(Format::Zip);
    }
    if file_name.ends_with(".gz") {
        return Ok(Format::Gz);
    }
    match UNSUPPORTED_SUFFIXES
        .iter()
        .find(|suffix| file_name.ends_with(**suffix))
    {
        Some(suffix) => {
            Err(AssetError::UnsupportedFormat(suffix.trim_start_matches('.').to_string()))
        }
        None => Ok(Format::File),
    }
}

/// The file name and the format of the download `entry` names for `target`.
pub(crate) fn named_download(
    entry: &Entry,
    target: &Target,
    context: VersionContext<'_>,
) -> Result<(String, Format), AssetError> {
    let (_, file_name) = source_of(entry, target, &asset_fields(entry, target, context))?;
    let format = format_of(entry, &file_name)?;
    Ok((file_name, format))
}

/// The commands `entry` lists in `files`, in the download named `file_name`.
pub(crate) fn listed_commands(
    entry: &Entry,
    target: &Target,
    context: VersionContext<'_>,
    (file_name, format): (&str, Format),
) -> Result<BTreeMap<String, String>, AssetError> {
    commands_of(entry, target, (file_name, format), asset_fields(entry, target, context))
}

/// The name of the one command of an entry that lists no `files`.
fn default_command(entry: &Entry) -> &str {
    let name = entry
        .text("name")
        .or_else(|| entry.text("repo_name"))
        .unwrap_or_default();
    name.rsplit('/').next().unwrap_or(name)
}

fn commands_of(
    entry: &Entry,
    target: &Target,
    (file_name, format): (&str, Format),
    mut fields: Fields<'_>,
) -> Result<BTreeMap<String, String>, AssetError> {
    let mut files: Vec<(&str, Option<&str>)> = entry
        .items("files")
        .filter_map(|file| {
            let source = file.get("src").and_then(serde_json::Value::as_str);
            Some((file.get("name")?.as_str()?, source))
        })
        .collect();
    if files.is_empty() {
        files.push((default_command(entry), None));
    }
    fields.insert("Asset", file_name.to_string());
    fields.insert("AssetWithoutExt", without_extension(file_name, entry).to_string());
    let single_file = files[0].0;
    let version = fields["Version"].clone();
    files
        .into_iter()
        .map(|(command, source)| {
            fields.insert("FileName", command.to_string());
            let path = match (format, source) {
                (Format::File | Format::Gz, _) => single_file.to_string(),
                (_, None) => command.to_string(),
                (_, Some(source)) => render(source, &fields).map_err(AssetError::Template)?,
            };
            Ok((command.to_string(), stored_path(&path, format, entry, (target, &version))))
        })
        .collect()
}

/// `file_name` without the extension of its tar compression, or `None` when
/// it names no compressed tar archive.
pub(crate) fn tar_archive_stem(file_name: &str) -> Option<&str> {
    TAR_GZ_SUFFIXES
        .into_iter()
        .chain(TAR_XZ_SUFFIXES)
        .chain([TAR_ZST_SUFFIX])
        .find_map(|suffix| file_name.strip_suffix(suffix))
}

fn without_extension<'a>(file_name: &'a str, entry: &Entry) -> &'a str {
    let declared = entry
        .text("format")
        .map(|format| format!(".{format}"));
    let suffixes = TAR_GZ_SUFFIXES
        .into_iter()
        .chain(TAR_XZ_SUFFIXES)
        .chain([TAR_ZST_SUFFIX, ".zip"]);
    declared
        .as_deref()
        .into_iter()
        .chain(suffixes)
        .find_map(|suffix| file_name.strip_suffix(suffix))
        .unwrap_or(file_name)
}

/// The path pnpm stores a program under.
///
/// - A tar archive loses its top-level directory, as an npm tarball does: a
///   path of several segments is stored without its first.
/// - On Windows the registry leaves `.exe` out of a program's name.
fn stored_path(
    path: &str,
    format: Format,
    entry: &Entry,
    (target, version): (&Target, &str),
) -> String {
    let path = path.trim_start_matches("./");
    let path = match (format, path.split_once('/')) {
        (Format::TarGz | Format::TarXz | Format::TarZst, Some((_, rest))) => rest,
        _ => path,
    };
    let completes = entry.value("complete_windows_ext").and_then(serde_json::Value::as_bool);
    if target.goos == "windows" && completes.unwrap_or(true) && !has_extension(path, version) {
        format!("{path}.exe")
    } else {
        path.to_string()
    }
}

#[cfg(test)]
mod tests;
