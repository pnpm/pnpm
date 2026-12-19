//! `registry`-storage changelog composition and the publication check that
//! gates intent garbage-collection. The registry access the pure
//! `pnpm-versioning` crate deliberately lacks lives here, in the CLI, which
//! already builds a registry client for publish. Mirrors the TypeScript
//! `releasing/commands/src/publish/previousChangelog.ts`.

pub use pnpm_package_manifest::published_name;

use crate::cli_args::{
    registry_client::{
        apply_auth_and_otp,
        auth_header_for_package,
        build_registry_client,
        package_endpoint_url,
        resolve_registries_with_override,
        resolve_registry_for_package,
    },
    release_notes::{
        ComposedNotes,
        notes_registry_of_manifest,
        registry_holds_notes,
        registry_notes_contain,
    },
};
use flate2::read::MultiGzDecoder;
use futures_util::StreamExt;
use miette::IntoDiagnostic;
use pnpm_config::Config;
use pnpm_network::{
    ThrottledClient,
    redact_url_credentials,
};
use pnpm_registry::{
    Package,
    PackageVersion,
};
use pnpm_versioning::{
    ChangelogStorage,
    ReleasePlan,
    changelog_storage,
    list_pending_changelogs,
    read_pending_changelog,
    render_changelog,
};
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    io::Read,
    path::Path,
};
use tar::Archive;

mod unparked;

use unparked::{
    UnparkedRelease,
    unparked_releases_of_pending_intents,
};

const CHANGELOG_ENTRY: &str = "package/CHANGELOG.md";

/// The inputs [`unpublished_release_dirs`] probes the registry with.
pub struct ReleaseRegistryOptions<'a> {
    pub config: &'a Config,
    pub published_names: &'a HashMap<String, String>,
    pub private_dirs: &'a HashSet<String>,
}

/// Caps the previous tarball we buffer and decompress to compose the changelog.
/// The bytes come from a registry/proxy, so an unbounded read or a highly
/// compressible ("gzip bomb") tarball could OOM release automation. A composed
/// changelog is best-effort (exceeding the cap just skips the history prepend)
/// so this bound can be generous while still defeating the amplification attack.
const MAX_TARBALL_BYTES: u64 = 256 * 1024 * 1024;

/// The composed CHANGELOG.md to pack for a `registry`-storage release of the
/// project at `project_dir`: its parked section rendered on top of the
/// previously published version's changelog. `None` unless storage is
/// `registry` and the release has a parked section (an ordinary `pnpm pack`
/// of a project that is not mid-release).
pub async fn compose_registry_changelog(
    config: &Config,
    project_dir: &Path,
) -> miette::Result<Option<Vec<u8>>> {
    if changelog_storage(Some(&config.versioning)) != ChangelogStorage::Registry {
        return Ok(None);
    }
    let Some(workspace_dir) = config.workspace_dir.as_deref() else {
        return Ok(None);
    };
    let Some(manifest) =
        pnpm_package_manifest::safe_read_project_manifest_from_dir(project_dir).ok().flatten()
    else {
        return Ok(None);
    };
    let Some(name) = manifest.get("name").and_then(serde_json::Value::as_str) else {
        return Ok(None);
    };
    let Some(version) = manifest.get("version").and_then(serde_json::Value::as_str) else {
        return Ok(None);
    };
    let published = published_name(&manifest).unwrap_or(name);
    if notes_registry_of_manifest(config, &manifest).is_some() {
        return Ok(None);
    }
    let Some(section) = read_pending_changelog(workspace_dir, name, version)? else {
        return Ok(None);
    };
    let previous = match build_registry_client(config) {
        Ok(client) => {
            fetch_changelog((&client, config), published, VersionPick::PreviousTo(version)).await
        }
        Err(_) => None,
    };
    Ok(Some(render_changelog(previous.as_deref(), published, &section).into_bytes()))
}

/// The set of `package@version` keys the registry confirms, the gate
/// `apply_release_plan` uses to garbage-collect consumed intents and parked
/// sections in `registry` storage. Empty in `repository` storage. The checks
/// run concurrently.
///
/// - A parked release is confirmed when the registry holds its section. This
///   covers a dependency-propagated release too, which has a section but no
///   ledger entry. A release bound for a registry that stores release notes,
///   a key of `notes_registries`, is confirmed by its notes instead of its
///   tarball.
/// - A ledger entry with no parked section is confirmed when the registry
///   holds the changelog entries of the intent files it names that still
///   exist, or, when none has a summary, when its version is published.
///   Its section was collected on an earlier confirmation, committed
///   under `repository` storage, or lost before publication; only the last
///   leaves the entries missing, and then the intents are kept. Only entries
///   naming an existing intent file are probed, so the cost is bounded by the
///   pending intents, not by history.
pub async fn confirmed_published_versions(
    config: &Config,
    workspace_dir: &Path,
    published_names: &HashMap<String, String>,
    notes_registries: &HashMap<String, String>,
) -> miette::Result<HashSet<String>> {
    if changelog_storage(Some(&config.versioning)) != ChangelogStorage::Registry {
        return Ok(HashSet::new());
    }
    let probe = ReleaseProbe {
        config,
        workspace_dir,
        client: build_registry_client(config)?,
        publications: pnpm_versioning::read_parked_publications(workspace_dir)?,
        ledger: pnpm_versioning::read_ledger(workspace_dir)?,
        published_names,
        notes_registries,
    };
    let parked = list_pending_changelogs(workspace_dir)?;
    let unparked = unparked_releases_of_pending_intents(workspace_dir, &probe.ledger, &parked)?;
    let parked_checks = parked
        .into_iter()
        .map(|(name, version)| probe.confirm(name, version));
    let unparked_checks = unparked
        .into_iter()
        .map(|release| probe.confirm_unparked(release));
    let (parked_confirmed, unparked_confirmed) = futures_util::future::join(
        futures_util::future::join_all(parked_checks),
        futures_util::future::join_all(unparked_checks),
    )
    .await;
    Ok(parked_confirmed
        .into_iter()
        .chain(unparked_confirmed)
        .flatten()
        .collect())
}

/// What [`confirmed_published_versions`] checks each parked release with.
struct ReleaseProbe<'a> {
    config: &'a Config,
    workspace_dir: &'a Path,
    client: ThrottledClient,
    publications: Vec<pnpm_versioning::ParkedPublication>,
    ledger: pnpm_versioning::Ledger,
    published_names: &'a HashMap<String, String>,
    notes_registries: &'a HashMap<String, String>,
}

impl ReleaseProbe<'_> {
    /// The name the release of `name` (`key` is its `name@version`) was
    /// published under, and the registry that stores its notes, if one does.
    /// The parked file is keyed by the manifest name, which is what the
    /// ledger joins on; the registry only knows the published one. The
    /// ledger names the project that released, whose manifest answers both:
    /// same-named projects on different version lines may rename themselves
    /// or publish to different registries. A hand-written entry without a
    /// dir falls back to the name.
    fn release_target(&self, name: &str, key: &str) -> (String, Option<String>) {
        let manifest = self.ledger
            .get(key)
            .and_then(pnpm_versioning::LedgerEntry::dir)
            .and_then(|dir| {
                let path =
                    pnpm_package_manifest::project_manifest_path(&self.workspace_dir.join(dir));
                pnpm_package_manifest::PackageManifest::from_path(path).ok()
            });
        match manifest {
            Some(manifest) => {
                let manifest = manifest.value();
                let published = published_name(manifest).unwrap_or(name).to_owned();
                (published, notes_registry_of_manifest(self.config, manifest))
            }
            None => (
                self.published_names
                    .get(name)
                    .cloned()
                    .unwrap_or_else(|| name.to_owned()),
                self.notes_registries.get(name).cloned(),
            ),
        }
    }

    /// `name@version` when the registry holds every one of `release.entries`
    /// as a list item of this release: in its notes on a registry that
    /// stores them, else in its version's section of its tarball's
    /// changelog. With no entries there is no prose to lose, and the
    /// version needs only to be published on the registry it targets.
    async fn confirm_unparked(&self, release: UnparkedRelease) -> Option<String> {
        let UnparkedRelease { name, version, entries } = release;
        let key = format!("{name}@{version}");
        let (probe, registry) = self.release_target(&name, &key);
        let held = if entries.is_empty() {
            let registry = registry.unwrap_or_else(|| registry_for(self.config, &probe));
            is_version_published(&self.client, self.config, (&registry, &probe, &version))
                .await
                .unwrap_or(false)
        } else if let Some(registry) = registry {
            registry_notes_contain(
                &self.client,
                self.config,
                (&registry, &probe, &version),
                (&key, &entries),
            )
            .await
        } else {
            let changelog =
                fetch_changelog((&self.client, self.config), &probe, VersionPick::Exact(&version))
                    .await?;
            let changelog = pnpm_release_notes::normalize_line_endings(&changelog);
            let section = pnpm_versioning::composed_changelog_section(&changelog, &version)?;
            entries.iter().all(|entry| pnpm_versioning::holds_list_item(section, entry))
        };
        held.then_some(key)
    }

    /// `name@version` when the registry holds its parked section: in its
    /// notes on a registry that stores them, else in its tarball.
    async fn confirm(&self, name: String, version: String) -> Option<String> {
        let section = read_pending_changelog(self.workspace_dir, &name, &version).ok()??;
        let key = format!("{name}@{version}");
        let (probe, registry) = self.release_target(&name, &key);
        let probe = probe.as_str();
        let confirmed = match registry {
            Some(registry) => {
                let publication_note = self.publications
                    .iter()
                    .find(|publication| publication.members.contains(&key))
                    .map(|publication| publication.notes.as_str());
                let composed = ComposedNotes { version_note: &section, publication_note };
                notes_confirmed(&self.client, self.config, (&registry, probe, &version), &composed)
                    .await
            }
            None => {
                fetch_changelog((&self.client, self.config), probe, VersionPick::Exact(&version))
                    .await?
                    .contains(section.trim())
            }
        };
        confirmed.then_some(key)
    }
}

/// [`registry_holds_notes`], except that a release composed no notes for
/// needs only to be published.
async fn notes_confirmed(
    client: &ThrottledClient,
    config: &Config,
    (registry, name, version): (&str, &str, &str),
    composed: &ComposedNotes<'_>,
) -> bool {
    let has_notes = !composed.version_note.trim().is_empty()
        || composed.publication_note.is_some_and(|note| !note.trim().is_empty());
    if has_notes {
        return registry_holds_notes(client, config, (registry, name, version), composed).await;
    }
    is_version_published(client, config, (registry, name, version)).await.unwrap_or(false)
}

/// Manifest name → the registry that stores release notes it publishes to,
/// for every workspace project bound for one.
pub fn notes_registries_by_name(
    config: &Config,
    projects: &[pnpm_workspace::Project],
) -> HashMap<String, String> {
    projects
        .iter()
        .filter_map(|project| {
            let manifest = project.manifest.value();
            let name = manifest.get("name")?.as_str()?;
            Some((name.to_string(), notes_registry_of_manifest(config, manifest)?))
        })
        .collect()
}

/// The registry that stores notes the project in `project_dir` publishes
/// to, read from its manifest.
pub fn notes_registry_of_dir(config: &Config, project_dir: &Path) -> Option<String> {
    let manifest = pnpm_package_manifest::PackageManifest::from_path(
        pnpm_package_manifest::project_manifest_path(project_dir),
    )
    .ok()?;
    notes_registry_of_manifest(config, manifest.value())
}

/// Manifest name → published name, for every workspace project that renames
/// itself with `publishConfig.name`. Projects that publish under their
/// manifest name are absent, so a lookup miss means "no rename".
pub fn published_names(projects: &[pnpm_workspace::Project]) -> HashMap<String, String> {
    let mut renames = HashMap::new();
    for project in projects {
        let manifest = project.manifest.value();
        let (Some(name), Some(published)) =
            (manifest.get("name").and_then(serde_json::Value::as_str), published_name(manifest))
        else {
            continue;
        };
        if published != name {
            renames.insert(name.to_string(), published.to_string());
        }
    }
    renames
}

/// The releases in `plan` whose current version the registry does not have.
/// `AssembleReleasePlanOptions::unpublished_dirs`. Probe failures propagate.
/// A release is keyed by its manifest name, so [`published_names`] translates it
/// for the probe; without that a renamed project reads as never published and
/// debuts at its manifest version on every release. A release in
/// `private_dirs` is never probed and counts as published. Mirrors the
/// TypeScript `resolveUnpublishedDirs`.
pub async fn unpublished_release_dirs(
    plan: &ReleasePlan,
    options: &ReleaseRegistryOptions<'_>,
) -> miette::Result<HashSet<String>> {
    // Debug-only test seam, compiled out of release builds: the engine tests
    // advance manifests without publishing, so they force "all published".
    #[cfg(debug_assertions)]
    if std::env::var_os("PACQUET_ASSUME_VERSIONS_PUBLISHED").is_some() {
        return Ok(HashSet::new());
    }
    let releases: Vec<_> = plan.releases
        .iter()
        .filter(|release| !options.private_dirs.contains(&release.dir))
        .collect();
    if releases.is_empty() {
        return Ok(HashSet::new());
    }
    // One client for the batch; its per-origin semaphore bounds the fan-out.
    let client = build_registry_client(options.config)?;
    let checks = releases
        .into_iter()
        .map(|release| {
            let client = &client;
            let probe = options.published_names
                .get(&release.name)
                .map(String::as_str)
                .unwrap_or(release.name.as_str());
            async move {
                let registry = registry_for(options.config, probe);
                let published = is_version_published(
                    client,
                    options.config,
                    (&registry, probe, &release.version.current),
                )
                .await?;
                Ok::<_, miette::Report>((release.dir.clone(), published))
            }
        });
    let probed = futures_util::future::try_join_all(checks).await?;
    Ok(probed
        .into_iter()
        .filter_map(|(dir, published)| (!published).then_some(dir))
        .collect())
}

/// Whether `registry` has `name@version` published. A 404 reads as
/// unpublished; any other failure errors.
async fn is_version_published(
    client: &ThrottledClient,
    config: &Config,
    (registry, name, version): (&str, &str, &str),
) -> miette::Result<bool> {
    let url = package_endpoint_url(registry, name).unwrap_or_else(|_| format!("{registry}{name}"));
    let guard = client.acquire_for_url(&url).await.into_diagnostic()?;
    let request = guard
        .get(&url)
        .header(
            "accept",
            "application/vnd.npm.install-v1+json; q=1.0, application/json; q=0.8, */*",
        );
    let auth_header = auth_header_for_package(config, &url, name);
    let response =
        apply_auth_and_otp(request, auth_header.as_deref(), None).send().await.into_diagnostic()?;
    let status = response.status();
    if status.as_u16() == 404 {
        return Ok(false);
    }
    if !status.is_success() {
        let display_url = redact_url_credentials(&url);
        return Err(miette::miette!(
            "registry returned status {status} for {display_url} while checking whether {name}@{version} is published",
        ));
    }
    let package: Package = response.json().await.into_diagnostic()?;
    Ok(package.versions.contains_key(version))
}

enum VersionPick<'a> {
    Exact(&'a str),
    PreviousTo(&'a str),
}

/// Best-effort fetch of a published version's `CHANGELOG.md`. `None` when the
/// package or version is not published or its tarball carried no changelog.
/// Errors resolve to `None`: for the previous-version prepend that just starts
/// a fresh changelog, and for the publication check that keeps the intent.
async fn fetch_changelog(
    (client, config): (&ThrottledClient, &Config),
    name: &str,
    pick: VersionPick<'_>,
) -> Option<String> {
    let registry = registry_for(config, name);
    let package = Package::fetch_from_registry(name, client, &registry, &config.auth_headers)
        .await
        .ok()?;
    let version = match pick {
        VersionPick::Exact(version) => {
            package.versions.contains_key(version).then(|| version.to_string())?
        }
        VersionPick::PreviousTo(version) => previous_version(&package, version)?,
    };
    let tarball_url =
        tarball_url_of(config, &registry, name, &version, &*package.versions.get(&version)?);
    let (_guard, response) = pnpm_network::PackageRequest {
        url: &tarball_url,
        package: name,
        auth: &config.auth_headers,
        headers: reqwest::header::HeaderMap::new(),
        method: reqwest::Method::GET,
        priority: pnpm_network::UNPRIORITIZED,
    }
    .send_once(client)
    .await
    .inspect_err(|error| {
        if error.is_builder() {
            tracing::warn!(reason = %pnpm_network::walk_reqwest_chain(error), "Cannot configure the changelog download");
        }
    })
    .ok()?;
    changelog_from_response(response).await
}

async fn changelog_from_response(response: reqwest::Response) -> Option<String> {
    if !response.status().is_success() {
        return None;
    }
    // Bound the actual download rather than trusting `content-length` (which may
    // be absent or lie): stream the body and stop once it exceeds the cap.
    let mut stream = response.bytes_stream();
    let mut body: Vec<u8> = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.ok()?;
        if body.len() as u64 + chunk.len() as u64 > MAX_TARBALL_BYTES {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    extract_entry(&body, CHANGELOG_ENTRY)
}

/// The version's tarball URL. A registry with a declared layout, such as a
/// pnpr tar registry, may name none.
fn tarball_url_of(
    config: &Config,
    registry: &str,
    name: &str,
    version: &str,
    distribution: &PackageVersion,
) -> String {
    match distribution.as_tarball_url() {
        "" => pnpm_lockfile::npm_tarball_url(
            name,
            version,
            pnpm_lockfile::TarballUrlOptions {
                registry,
                server_type: pnpm_lockfile::registry_server_type(
                    &config.registry_options_by_url,
                    registry,
                ),
            },
        ),
        tarball_url => tarball_url.to_string(),
    }
}

/// Highest published version of the package that is semver-lower than `version`.
fn previous_version(package: &Package, version: &str) -> Option<String> {
    let target: node_semver::Version = version.parse().ok()?;
    package.versions
        .keys()
        .filter_map(|key| {
            key.parse::<node_semver::Version>()
                .ok()
                .map(|parsed| (parsed, key))
        })
        .filter(|(parsed, _)| *parsed < target)
        .max_by(|(left, _), (right, _)| left.cmp(right))
        .map(|(_, key)| key.clone())
}

/// The registry a package's metadata is read from, with the trailing slash
/// the request paths are joined onto.
fn registry_for(config: &Config, name: &str) -> String {
    let registries = resolve_registries_with_override(config, None);
    resolve_registry_for_package(&registries, name, None)
}

/// Reads one entry's contents out of a gzipped tarball buffer. Decompression is
/// capped (see [`MAX_TARBALL_BYTES`]) by reading at most that many inflated
/// bytes; a gzip bomb truncates past the cap and yields no entry.
/// `tarball` is a `.tgz`, or the plain tar a tar registry serves.
pub(crate) fn extract_entry(tarball: &[u8], entry_name: &str) -> Option<String> {
    let reader: Box<dyn std::io::Read + '_> = if tarball.starts_with(&[0x1f, 0x8b]) {
        Box::new(MultiGzDecoder::new(tarball))
    } else {
        Box::new(tarball)
    };
    let mut archive = Archive::new(reader.take(MAX_TARBALL_BYTES));
    archive.set_max_metadata_size(Some(pnpm_tarball::MAX_TARBALL_METADATA_BYTES));
    archive.set_read_like_node_tar(true);
    for entry in archive.entries().ok()? {
        let mut entry = entry.ok()?;
        if entry.path().ok()?.to_str() == Some(entry_name) {
            let mut contents = String::new();
            entry.read_to_string(&mut contents).ok()?;
            return Some(contents);
        }
    }
    None
}
