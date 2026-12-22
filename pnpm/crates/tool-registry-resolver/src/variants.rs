//! The lockfile variants of one version of a tool: one download per
//! platform, each with its hash.

use pnpm_crypto_shasums_file::sha256_hex_to_sri;
use pnpm_github_releases::Release;
use pnpm_lockfile::{
    BinaryArchive,
    BinaryResolution,
    BinarySpec,
    LockfileResolution,
    PlatformAssetResolution,
    PlatformAssetTarget,
    PlatformSelector,
    retain_platform_variants,
};
use ssri::Integrity;

use crate::{
    asset::{
        Asset,
        AssetError,
        Format,
        Source,
        asset_for,
    },
    entry::Entry,
    platform::{
        Libc,
        Target,
        targets,
    },
};

/// One platform's download, before its hash is known.
#[derive(Debug, Clone, PartialEq)]
pub struct Download {
    pub target: Target,
    pub url: String,
    pub asset: Asset,
    /// The hash GitHub reports for the asset. `None` leaves the download to
    /// be hashed.
    pub integrity: Option<Integrity>,
}

/// The downloads of `release` for every platform `entry` lists, where
/// `entry` holds the fields of the release's version.
///
/// A platform whose asset the release lacks is left out, as is one pnpm
/// cannot install the tool on. The reason is returned when that platform is
/// `host`, or when no platform is left.
pub(crate) fn downloads_for(
    entry: &Entry,
    release: &Release,
    host: &PlatformSelector,
    resolve: Option<&[PlatformSelector]>,
) -> Result<Vec<Download>, AssetError> {
    let context = entry.version_context(&release.tag);
    let mut found = Vec::new();
    let mut first_error = None;
    for target in targets(entry) {
        if resolve.is_some_and(|platforms| {
            !platforms.iter().any(|platform| may_be_for(&target, platform))
        }) {
            continue;
        }
        match asset_for(&target.fields_of(entry), &target, context) {
            Ok(Some(asset)) => found.extend(
                download(target, asset, release).filter(|download| download.is_wanted(resolve)),
            ),
            Ok(None) => {}
            Err(error) if may_be_for(&target, host) => return Err(error),
            Err(error) => first_error = first_error.or(Some(error)),
        }
    }
    match (found.is_empty(), first_error) {
        (true, Some(error)) => Err(error),
        _ => Ok(found),
    }
}

/// Whether any resolved platform target of `entry` downloads from a GitHub
/// Release asset.
pub(crate) fn needs_release_assets(entry: &Entry, resolve: Option<&[PlatformSelector]>) -> bool {
    targets(entry)
        .into_iter()
        .any(|target| {
            let wanted = resolve.is_none_or(|platforms| {
                platforms.iter().any(|platform| may_be_for(&target, platform))
            });
            if !wanted {
                return false;
            }
            let fields = target.fields_of(entry);
            target.is_supported_by(&fields)
                && !fields.flag("no_asset")
                && fields.text("error_message").is_none()
                && fields.text("type") == Some("github_release")
        })
}

/// Whether an install on `host` may take the download of `target`, before
/// the download is known. [`Download::is_for`] answers for a known one.
pub(crate) fn may_be_for(target: &Target, host: &PlatformSelector) -> bool {
    admits(&lockfile_targets(target, Build::Unmarked), host)
}

impl Download {
    /// Whether an install on `host` takes this download.
    pub(crate) fn is_for(&self, host: &PlatformSelector) -> bool {
        admits(&self.lockfile_targets(), host)
    }

    /// Whether this download is for some platform: one of the `resolve`
    /// platforms, or any when `resolve` is `None`.
    fn is_wanted(&self, resolve: Option<&[PlatformSelector]>) -> bool {
        let targets = self.lockfile_targets();
        match resolve {
            Some(platforms) => platforms.iter().any(|platform| admits(&targets, platform)),
            None => !targets.is_empty(),
        }
    }

    fn lockfile_targets(&self) -> Vec<PlatformAssetTarget> {
        lockfile_targets(&self.target, Build::of(self.asset.file_name()))
    }
}

fn admits(targets: &[PlatformAssetTarget], host: &PlatformSelector) -> bool {
    targets
        .iter()
        .any(|target| target.admits(host))
}

pub(crate) fn download(target: Target, asset: Asset, release: &Release) -> Option<Download> {
    let (url, integrity) = match &asset.source {
        Source::Url(url) => (url.clone(), None),
        Source::ReleaseAsset(name) => {
            let file = release.assets
                .iter()
                .find(|file| &file.name == name)?;
            let digest = file.digest
                .as_deref()
                .and_then(|digest| digest.strip_prefix("sha256:"));
            let integrity = digest
                .and_then(sha256_hex_to_sri)
                .map(|sri| sri.parse())
                .and_then(Result::ok);
            (file.url.clone(), integrity)
        }
    };
    Some(Download { target, url, asset, integrity })
}

/// The lockfile variants of `downloads`. Platforms that share a download
/// share a variant. A download without a hash, or for no platform, is left
/// out.
#[must_use]
pub fn variants(
    downloads: &[Download],
    resolve: Option<&[PlatformSelector]>,
) -> Vec<PlatformAssetResolution> {
    let mut variants: Vec<PlatformAssetResolution> = Vec::new();
    for download in downloads {
        let Some(integrity) = download.integrity.clone() else {
            continue;
        };
        let resolution = LockfileResolution::Binary(BinaryResolution {
            url: download.url.clone(),
            integrity,
            bin: BinarySpec::Map(download.asset.commands.clone()),
            archive: archive_of(download.asset.format),
            prefix: None,
        });
        let targets = download.lockfile_targets();
        if targets.is_empty() {
            continue;
        }
        match variants
            .iter_mut()
            .find(|variant| variant.resolution == resolution)
        {
            Some(variant) => variant.targets.extend(targets),
            None => variants.push(PlatformAssetResolution { resolution, targets }),
        }
    }
    if let Some(resolve) = resolve {
        retain_platform_variants(&mut variants, resolve);
    }
    variants
}

pub(crate) fn archive_of(format: Format) -> BinaryArchive {
    match format {
        Format::TarGz => BinaryArchive::Tarball,
        Format::Zip => BinaryArchive::Zip,
        Format::File => BinaryArchive::File,
        Format::Gz => BinaryArchive::Gz,
        Format::TarXz => BinaryArchive::TarXz,
        Format::TarZst => BinaryArchive::TarZst,
    }
}

/// The lockfile marks only a musl build. A Linux download of an entry that
/// does not tell the C libraries apart is offered to both, since most such
/// programs are linked statically, unless it is a [`Build::Glibc`]. A
/// [`Build::Glibc`] download for a musl target is for no platform.
fn lockfile_targets(target: &Target, build: Build) -> Vec<PlatformAssetTarget> {
    let with_libc = |libc: Option<&str>| PlatformAssetTarget {
        os: target.os().to_string(),
        cpu: target.cpu().to_string(),
        libc: libc.map(str::to_string),
    };
    match (target.goos, target.libc, build) {
        ("linux", None, Build::Unmarked) => {
            vec![with_libc(None), with_libc(Some(Libc::Musl.as_str()))]
        }
        #[expect(
            clippy::match_same_arms,
            reason = "spells out the glibc case the doc comment contrasts with an unmarked build"
        )]
        ("linux", None, Build::Glibc) => vec![with_libc(None)],
        (_, Some(Libc::Musl), Build::Glibc) => Vec::new(),
        (_, Some(Libc::Musl), Build::Unmarked) => vec![with_libc(Some(Libc::Musl.as_str()))],
        _ => vec![with_libc(None)],
    }
}

/// The C library a download's file name says it is linked against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Build {
    /// Linked against glibc, such as `tool-aarch64-unknown-linux-gnu.tar.gz`.
    Glibc,
    Unmarked,
}

impl Build {
    fn of(file_name: &str) -> Self {
        let file_name = file_name.to_ascii_lowercase();
        let glibc = ["linux-gnu", "-gnu.", "_gnu.", "glibc"]
            .iter()
            .any(|marker| file_name.contains(marker));
        if glibc { Self::Glibc } else { Self::Unmarked }
    }
}

#[cfg(test)]
mod tests;
