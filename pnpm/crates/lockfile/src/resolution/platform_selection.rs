//! Picking the variant of a [`VariationsResolution`](super::VariationsResolution) that a platform installs.

use super::{
    PlatformAssetResolution,
    PlatformAssetTarget,
};

/// Host triple used to pick a variant out of a [`VariationsResolution`](super::VariationsResolution).
///
/// `libc`'s tri-state encodes the `string | null | undefined` shape:
///
/// - `None`, the host's libc constraint is irrelevant (macOS, Windows,
///   BSD, ...). Matches a variant whose `libc` is `None` (the default
///   build); a `libc: "musl"` variant is rejected since `musl` is a
///   non-default, non-interchangeable artifact.
/// - `Some("glibc")`, Linux with glibc. Same matching rule as `None`:
///   the default variant wins, musl variants are skipped. `null` and
///   `"glibc"` collapse into the same arm because the variant emitter
///   only annotates non-glibc builds.
/// - `Some("musl")`, Linux with musl. Requires an exact `libc:
///   "musl"` annotation on the variant, so the glibc default doesn't
///   silently install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformSelector {
    pub os: String,
    /// Node.js's `process.arch` name, as [`selector_cpu`] spells it.
    pub cpu: String,
    pub libc: Option<String>,
}

/// Pick the variant whose target list contains the host triple, or
/// `None` if no variant matches.
///
/// Iterates `variants` in declaration order and returns the first
/// [`PlatformAssetResolution`] whose `targets[]` contains an `(os, cpu,
/// libc?)` triple matching `selector`.
#[must_use]
pub fn select_platform_variant<'a>(
    variants: &'a [PlatformAssetResolution],
    selector: &PlatformSelector,
) -> Option<&'a PlatformAssetResolution> {
    variants
        .iter()
        .find(|variant| {
            variant.targets
                .iter()
                .any(|target| target.admits(selector))
        })
}

/// Keep the targets that one of `platforms` installs, and the variants
/// left with a target.
pub fn retain_platform_variants(
    variants: &mut Vec<PlatformAssetResolution>,
    platforms: &[PlatformSelector],
) {
    for variant in variants.iter_mut() {
        variant.targets.retain(|target| {
            platforms
                .iter()
                .any(|platform| target.admits(platform))
        });
    }
    variants.retain(|variant| !variant.targets.is_empty());
}

impl PlatformAssetTarget {
    /// Whether the host `selector` describes installs this target's variant.
    /// The target may spell the CPU as [`node_archive_cpu`] does.
    #[must_use]
    pub fn admits(&self, selector: &PlatformSelector) -> bool {
        self.os == selector.os
            && (self.cpu == selector.cpu
                || self.cpu == node_archive_cpu(&selector.os, &selector.cpu))
            && libc_matches(self.libc.as_deref(), selector.libc.as_deref())
    }
}

/// The byte order of a machine, which Node.js's name for POWER leaves open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByteOrder {
    Little,
    Big,
}

impl ByteOrder {
    /// The byte order of a machine Rust's target triple names `arch`, as
    /// far as a [`PlatformSelector`] tells it: `powerpc64` is big-endian
    /// POWER, and every other architecture counts as little-endian.
    #[must_use]
    pub fn of_target_arch(arch: &str) -> Self {
        if arch == "powerpc64" { Self::Big } else { Self::Little }
    }
}

/// The [`PlatformSelector::cpu`] of a machine Node.js names `os` and `cpu`.
///
/// Node.js names both POWER byte orders `ppc64`. Big-endian Linux POWER is
/// `ppc64be`, as `supportedArchitectures` names it, so that it matches no
/// `ppc64le` download. Other systems keep `ppc64`, which nodejs.org uses for
/// its big-endian AIX archive.
#[must_use]
pub fn selector_cpu<'cpu>(os: &str, cpu: &'cpu str, byte_order: ByteOrder) -> &'cpu str {
    match (os, cpu, byte_order) {
        ("linux", "ppc64", ByteOrder::Big) => "ppc64be",
        _ => cpu,
    }
}

/// The CPU name of nodejs.org's archive for the Node.js `os` and `cpu`:
/// `armv7l`, `x86` on Windows, and `ppc64le` on Linux. Node.js runtime
/// variants name their targets' CPUs this way.
#[must_use]
pub fn node_archive_cpu<'cpu>(os: &str, cpu: &'cpu str) -> &'cpu str {
    match (os, cpu) {
        (_, "arm") => "armv7l",
        ("win32", "ia32") => "x86",
        ("linux", "ppc64") => "ppc64le",
        _ => cpu,
    }
}

/// Check whether a variant's `libc` annotation matches the host
/// selector's `libc` value.
///
/// The contract is asymmetric on purpose: `None` and `"glibc"` on the
/// selector side both demand `None` on the variant (the unannotated
/// default), so a `musl` variant cannot win for a glibc host. A
/// non-default selector value (e.g. `"musl"`) requires the variant to
/// declare the exact same value.
pub(super) fn libc_matches(variant_libc: Option<&str>, requested_libc: Option<&str>) -> bool {
    match requested_libc {
        None | Some("glibc") => variant_libc.is_none(),
        Some(requested) => variant_libc == Some(requested),
    }
}
