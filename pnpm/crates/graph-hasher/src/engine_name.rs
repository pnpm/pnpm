pub use pnpm_detect_libc::{
    host_arch,
    host_platform,
};

/// Compute pnpm's `ENGINE_NAME` string, the same value pnpm uses
/// as the side-effects cache key prefix.
///
/// The format is `<platform>;<arch>;node<major>`, where `platform`
/// and `arch` use Node's naming scheme (the JS equivalent is
/// `` `${process.platform};${process.arch};node${process.version.split('.')[0].substring(1)}` ``).
///
/// `node_major` is the Node major version (e.g. `20`, `22`, `24`).
/// Callers pass it as a number because the discovery side (spawning
/// `node --version` or reading `npm_node_execpath`) is policy and
/// doesn't belong in this hasher crate.
///
/// `platform` and `arch` default to the running host via the
/// static `std::env::consts` constants mapped through Node's
/// naming scheme. Production callers can pass `None` to get the
/// host values; tests can pin both for cache-key round-trip.
#[must_use]
pub fn engine_name(node_major: u32, platform: Option<&str>, arch: Option<&str>) -> String {
    let platform = platform.unwrap_or_else(|| host_platform());
    let arch = arch.unwrap_or_else(|| host_arch());
    format!("{platform};{arch};node{node_major}")
}

/// [`engine_name`] without the `node<major>` segment:
/// `<platform>;<arch>`. The host part of the side-effects cache key of a
/// project that sets `sideEffectsCache.key.excludeNodeVersion`.
#[must_use]
pub fn engine_name_without_node(platform: Option<&str>, arch: Option<&str>) -> String {
    let platform = platform.unwrap_or_else(|| host_platform());
    let arch = arch.unwrap_or_else(|| host_arch());
    format!("{platform};{arch}")
}

/// Discover the host Node binary's major version by spawning
/// `node --version` and parsing the leading major-version digits
/// from its output.
///
/// Used by [`engine_name`] callers that don't have a Node version
/// pinned by config. Returns `None` when:
/// - `node` isn't on `PATH`,
/// - the binary fails to launch,
/// - or the leading token (after an optional `v` and before the
///   first `.`) isn't a parseable `u32`.
///
/// Callers should fall back to either a sentinel cache key (which
/// won't match any pnpm-written entry, safe) or skip the
/// cache-read entirely when this returns `None`.
#[must_use]
pub fn detect_node_major() -> Option<u32> {
    let raw = detect_node_version_raw()?;
    parse_node_version_output(&raw)
}

/// Discover the host Node binary's full version by spawning
/// `node --version` and stripping the leading `v`. Returns the
/// trimmed semver-shaped string (e.g. `"22.11.0"`) or `None` if
/// detection fails for any of the reasons listed on
/// [`detect_node_major`].
///
/// Pacquet's installability check needs the full version, not just the
/// major, because ranges like `>=14.18.0` would otherwise spuriously
/// reject `14.17.x`.
#[must_use]
pub fn detect_node_version() -> Option<String> {
    let raw = detect_node_version_raw()?;
    Some(
        raw.strip_prefix('v')
            .unwrap_or(&raw)
            .to_string(),
    )
}

/// The probe's answer for the life of the process. `node` resolves
/// through the process's own `PATH`, which the CLI never rewrites, so
/// every caller sees the same binary. Probing once matters for a
/// workspace whose projects keep their own lockfiles: each project's
/// install asks twice (the installability host and the engine name),
/// and on macOS concurrent launches of one binary serialize, so under
/// the per-project concurrency every probe waited on the others.
fn detect_node_version_raw() -> Option<String> {
    static CACHED: ProbeOnce = ProbeOnce::new();
    CACHED.get_or_probe(spawn_node_version_probe)
}

/// A probe result that is computed at most once. Callers that arrive
/// while the first probe is still running wait for its answer instead
/// of probing themselves.
struct ProbeOnce(std::sync::OnceLock<Option<String>>);

impl ProbeOnce {
    const fn new() -> Self {
        Self(std::sync::OnceLock::new())
    }

    fn get_or_probe(&self, probe: impl FnOnce() -> Option<String>) -> Option<String> {
        self.0.get_or_init(probe).clone()
    }
}

fn spawn_node_version_probe() -> Option<String> {
    let output = crate::process::Command::new("node")
        .arg("--version")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(
        std::str::from_utf8(&output.stdout)
            .ok()?
            .trim()
            .to_string(),
    )
}

/// Parse `v22.11.0`-style output from `node --version` to the major
/// version integer. Factored out so the parsing rule is unit-testable
/// without spawning `node`.
fn parse_node_version_output(stdout: &str) -> Option<u32> {
    // Tolerate a missing leading `v` for alternative Node-compat
    // runtimes that omit it.
    let after_v = stdout.strip_prefix('v').unwrap_or(stdout);
    let major = after_v.split('.').next()?;
    major.parse().ok()
}

/// Host libc implementation string. Three return values matching
/// pnpm's `'glibc' | 'musl' | null` (with `null` translated to
/// `"unknown"` so the call site stays infallible):
///
/// - `"musl"`, musl-based Linux.
/// - `"glibc"`, glibc-based Linux.
/// - `"unknown"`, non-Linux host (macOS, Windows, BSD, etc.) or
///   detection failure. `check_platform` treats this as "skip libc
///   constraint".
///
/// Delegates to [`pnpm_detect_libc::detect()`] for the
/// actual detection; see that function for the fallback chain. The
/// result is cached after the first call via [`std::sync::LazyLock`].
#[must_use]
pub fn host_libc() -> &'static str {
    use std::sync::LazyLock;

    static CACHED: LazyLock<&'static str> = LazyLock::new(|| {
        pnpm_detect_libc::detect().map_or("unknown", pnpm_detect_libc::Implementation::as_str)
    });
    *CACHED
}

#[cfg(test)]
mod tests;
