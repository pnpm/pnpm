//! The downloads of a `gh-release:` tool as the `ghReleaseTools` setting
//! describes them, with what it leaves out found by name.

use pnpm_github_releases::{
    Release,
    ReleaseAsset,
};
use pnpm_tarball::ArchiveFile;

use super::{
    MatchedAsset,
    ReleaseAssetError,
    Tokens,
    ToolNames,
    asset_with_command,
    platform_name,
    platform_text,
    release_assets,
};
use crate::{
    asset::{
        Asset,
        Format,
        Source,
        format_of,
        listed_commands,
        named_download,
    },
    entry::Entry,
    platform::{
        Libc,
        Target,
    },
};

/// The asset of `release` for each of `targets`: the one `entry` names for
/// the target, or else the one [`release_assets`] finds by name, in the
/// format `entry` declares for the target. `entry` is the tool's entry at
/// the release's version.
pub fn assets_for<'a>(
    release: &'a Release,
    targets: impl IntoIterator<Item = Target>,
    (entry, tool_names): (&Entry, ToolNames<'_>),
) -> Vec<Result<MatchedAsset<'a>, (Target, ReleaseAssetError)>> {
    let (named, guessed): (Vec<_>, Vec<_>) = targets
        .into_iter()
        .filter(|target| target.is_supported_by(entry))
        .map(|target| (target, target.fields_of(entry)))
        .partition(|(_, fields)| fields.text("asset").is_some());
    let (guessed, unreadable): (Vec<_>, Vec<_>) = guessed
        .iter()
        .map(|(target, fields)| declared_format(*target, fields))
        .partition(Result::is_ok);
    let guessed = guessed.into_iter().filter_map(Result::ok);
    named
        .iter()
        .map(|(target, fields)| named_asset(release, *target, (fields, tool_names)))
        .chain(
            unreadable
                .into_iter()
                .filter_map(Result::err)
                .map(Err),
        )
        .chain(release_assets(release, guessed, tool_names))
        .collect()
}

/// The format `entry` declares for `target`, when it declares one.
fn declared_format(
    target: Target,
    entry: &Entry,
) -> Result<(Target, Option<Format>), (Target, ReleaseAssetError)> {
    if entry.text("format").is_none() {
        return Ok((target, None));
    }
    match format_of(entry, "") {
        Ok(format) => Ok((target, Some(format))),
        Err(reason) => {
            Err((target, ReleaseAssetError::Entry { target: platform_name(&target), reason }))
        }
    }
}

/// The asset of `release` that `entry` names for `target`. `entry` holds
/// the fields `ghReleaseTools` gives the tool on `target`, `asset` among
/// them. As for an asset found by name, a Linux build whose name says it is
/// linked against glibc is for glibc only.
fn named_asset<'a>(
    release: &'a Release,
    target: Target,
    (entry, tool_names): (&Entry, ToolNames<'_>),
) -> Result<MatchedAsset<'a>, (Target, ReleaseAssetError)> {
    let platform = platform_name(&target);
    let (name, format) = named_download(entry, &target, entry.version_context(&release.tag))
        .map_err(|reason| {
            (target, ReleaseAssetError::Entry { target: platform.clone(), reason })
        })?;
    let Some(asset) = release.assets
        .iter()
        .find(|asset| asset.name == name)
    else {
        return Err((target, ReleaseAssetError::MissingAsset { target: platform, asset: name }));
    };
    let text = platform_text(&name, tool_names);
    let is_glibc_only = target.goos == "linux" && Tokens::of(&text).libc() == Some(Libc::Glibc);
    let libc = is_glibc_only.then_some(Libc::Glibc);
    Ok((Target { libc, ..target }, asset, format))
}

/// Whether `entry` names the tool's commands, so that they are not looked
/// for in the archive.
#[must_use]
pub fn lists_commands(entry: &Entry) -> bool {
    entry.items("files").next().is_some()
}

/// The download of a matched asset of `release`, with the commands `entry`
/// lists for the asset's platform. When it lists none, the command is
/// `command`, whose program is found in `files`, the files of the archive.
pub fn asset_with_commands(
    (target, asset, format): (&Target, &ReleaseAsset, Format),
    (entry, release): (&Entry, &Release),
    command: &str,
    files: &[ArchiveFile],
) -> Result<Asset, ReleaseAssetError> {
    let fields = target.fields_of(entry);
    if lists_commands(&fields) {
        asset_with_listed_commands((target, asset, format), &fields, &release.tag)
    } else {
        asset_with_command((target, asset, format), command, files)
    }
}

/// The download of a matched asset, with the commands `entry` lists in
/// `files`. `entry` holds the fields `ghReleaseTools` gives the tool on the
/// asset's platform, and `tag` is the release's.
fn asset_with_listed_commands(
    (target, asset, format): (&Target, &ReleaseAsset, Format),
    entry: &Entry,
    tag: &str,
) -> Result<Asset, ReleaseAssetError> {
    let commands =
        listed_commands(entry, target, entry.version_context(tag), (&asset.name, format))
            .map_err(|reason| ReleaseAssetError::Entry { target: platform_name(target), reason })?;
    Ok(Asset { source: Source::ReleaseAsset(asset.name.clone()), format, commands })
}
