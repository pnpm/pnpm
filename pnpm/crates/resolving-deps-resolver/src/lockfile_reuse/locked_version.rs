use super::locked_child_admits;
use node_semver::{
    Range,
    Version,
};
use pnpm_lockfile::{
    PkgName,
    PkgNameVerPeer,
    Prefix,
    RegistryContext,
    ResolvedDependencySpec,
};
use pnpm_semver_include_prerelease::IncludePrereleaseRange;
use pnpm_tool_protocol::{
    CrateToolRequest,
    PypiToolRequest,
    RegistryToolRequest,
    pypi_specifiers_admit,
    strip_tool_protocol,
};

/// Whether `bare_specifier` admits the version `spec` locked as `key` for
/// the importer dependency `alias`. `None` when the locked version or the
/// specifier has no comparable form.
pub(super) fn admits_locked_version(
    spec: &ResolvedDependencySpec,
    (alias, key): (&PkgName, &PkgNameVerPeer),
    bare_specifier: &str,
    registries: &RegistryContext,
) -> Option<bool> {
    let ver_peer = spec.version.ver_peer()?;
    if let Some((_, version)) = ver_peer.registry_tool() {
        return Some(tool_selector_keeps_locked_version(&spec.specifier, bare_specifier, version));
    }
    if let Some(version) = ver_peer.crate_version() {
        return Some(crate_keeps_locked_version(&spec.specifier, bare_specifier, (key, version)));
    }
    if let Some(version) = ver_peer.pypi_version() {
        return Some(pypi_keeps_locked_version(&spec.specifier, bare_specifier, (key, version)));
    }
    if ver_peer.prefix() == Prefix::Runtime {
        return Some(runtime_selector_keeps_locked_version(
            &spec.specifier,
            bare_specifier,
            ver_peer.version_semver()?,
        ));
    }
    locked_child_admits(alias, key, bare_specifier, registries)
}

/// Whether the range of a `runtime:` dependency of a package admits the
/// runtime version locked as `key`. A snapshot records no specifier to compare
/// a selector against, so a selector without a range admits nothing. `None`
/// when `key` is not a runtime.
pub(super) fn runtime_child_admits(key: &PkgNameVerPeer, bare_specifier: &str) -> Option<bool> {
    if key.suffix.prefix() != Prefix::Runtime {
        return None;
    }
    let locked_version = key.suffix.version_semver()?;
    let admits = strip_tool_protocol(bare_specifier)
        .map(|selector| split_release_channel(selector).1)
        .and_then(runtime_range)
        .is_some_and(|range| range.satisfies(locked_version));
    Some(admits)
}

/// Whether a `tool:` / `runtime:` dependency keeps its locked version: a range selector
/// names the locked release channel (`rc/^24` keeps only an `rc/` pin) and
/// admits `locked_version`, and any other selector is unchanged.
fn runtime_selector_keeps_locked_version(
    locked_specifier: &str,
    bare_specifier: &str,
    locked_version: &Version,
) -> bool {
    let (Some(locked), Some(wanted)) =
        (strip_tool_protocol(locked_specifier), strip_tool_protocol(bare_specifier))
    else {
        return locked_specifier == bare_specifier;
    };
    let (locked_channel, _) = split_release_channel(locked);
    let (wanted_channel, wanted_range) = split_release_channel(wanted);
    match runtime_range(wanted_range) {
        Some(range) => locked_channel == wanted_channel && range.satisfies(locked_version),
        None => locked == wanted,
    }
}

/// Whether a `crate:` dependency keeps its locked release: its requirement is
/// unchanged, names the locked crate, and admits the locked version. A crate
/// is resolved again whenever its requirement changes.
fn crate_keeps_locked_version(
    locked_specifier: &str,
    bare_specifier: &str,
    (key, locked_version): (&PkgNameVerPeer, &str),
) -> bool {
    let Some(request) = CrateToolRequest::parse(bare_specifier) else {
        return false;
    };
    locked_specifier == bare_specifier
        && key.name.to_string() == request.name
        && crate_requirement_admits(request.requirement, locked_version)
}

/// Whether a `pypi:` dependency keeps its locked release: its specifiers are
/// unchanged, name the locked distribution, and admit the locked version.
fn pypi_keeps_locked_version(
    locked_specifier: &str,
    bare_specifier: &str,
    (key, locked_version): (&PkgNameVerPeer, &str),
) -> bool {
    let Some(request) = PypiToolRequest::parse(bare_specifier) else {
        return false;
    };
    locked_specifier == bare_specifier
        && key.name.to_string() == request.normalized_name()
        && pypi_specifiers_admit(request.specifiers, locked_version)
}

/// Whether a `crate:` requirement admits `version`, as the release picker
/// reads it. A complete version admits that release alone, whatever its
/// build metadata, as `cargo install` does. An empty requirement admits any
/// release, since the picker takes a prerelease when the crate has no other.
fn crate_requirement_admits(requirement: &str, version: &str) -> bool {
    let Ok(version) = semver::Version::parse(version) else {
        return false;
    };
    if requirement.is_empty() {
        return true;
    }
    let requirement = match semver::Version::parse(requirement) {
        Ok(exact) => semver::VersionReq::parse(&format!("={exact}")),
        Err(_) => semver::VersionReq::parse(requirement),
    };
    requirement.is_ok_and(|requirement| requirement.matches(&version))
}

/// Whether an `aqua:` or `gh-release:` dependency keeps its locked version:
/// the edited specifier names the same tool, and its range admits
/// `locked_version`. A selector that is not a range keeps it only when it is
/// unchanged.
fn tool_selector_keeps_locked_version(
    locked_specifier: &str,
    bare_specifier: &str,
    locked_version: &str,
) -> bool {
    let (Some(locked), Some(wanted)) =
        (RegistryToolRequest::parse(locked_specifier), RegistryToolRequest::parse(bare_specifier))
    else {
        return locked_specifier == bare_specifier;
    };
    let range = wanted.selector.parse::<Range>().ok();
    match (range, locked_version.parse::<Version>()) {
        (Some(range), Ok(version)) => {
            (locked.source, locked.name) == (wanted.source, wanted.name)
                && range.satisfies(&version)
        }
        _ => locked == wanted,
    }
}

/// A release channel such as `rc` or `nightly` publishes only prereleases,
/// so a runtime range matches them the way the runtime resolvers pick.
fn runtime_range(range: &str) -> Option<IncludePrereleaseRange> {
    range
        .parse::<Range>()
        .ok()
        .map(|_| IncludePrereleaseRange::parse(range))
}

fn split_release_channel(selector: &str) -> (Option<&str>, &str) {
    match selector.split_once('/') {
        Some((channel, range)) => (Some(channel), range),
        None => (None, selector),
    }
}
