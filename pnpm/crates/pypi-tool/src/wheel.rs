//! The wheels of a distribution as its lockfile entry records them.

use pnpm_lockfile::{
    LockfileResolution,
    PlatformAssetResolution,
    PlatformAssetTarget,
    PypiResolution,
    VariationsResolution,
};

/// The resolution of an entry that pins `wheels`, or `None` when there are
/// none.
///
/// One wheel that names no platform is the resolution itself. Otherwise
/// each wheel is a variant with [`wheel_targets`], and a wheel that names
/// no platform comes last, with no target.
#[must_use]
pub fn wheel_resolution(mut wheels: Vec<PypiResolution>) -> Option<LockfileResolution> {
    wheels.sort_by(|left, right| {
        let order = |wheel: &PypiResolution| {
            (wheel_targets(wheel.file_name()).is_empty(), wheel.file_name().to_string())
        };
        order(left)
            .cmp(&order(right))
            .then_with(|| left.url.cmp(&right.url))
    });
    wheels.dedup();
    if let [wheel] = wheels.as_slice()
        && wheel_targets(wheel.file_name()).is_empty()
    {
        return wheels.pop().map(LockfileResolution::Pypi);
    }
    if wheels.is_empty() {
        return None;
    }
    let variants = wheels
        .into_iter()
        .map(|wheel| PlatformAssetResolution {
            targets: wheel_targets(wheel.file_name()),
            resolution: LockfileResolution::Pypi(wheel),
        })
        .collect();
    Some(LockfileResolution::Variations(VariationsResolution { variants }))
}

/// The platforms the wheel `file_name` names in its platform tag. Empty
/// for a wheel that runs on every platform, and for a tag pnpm does not
/// know.
#[must_use]
pub fn wheel_targets(file_name: &str) -> Vec<PlatformAssetTarget> {
    let stem = file_name.strip_suffix(".whl").unwrap_or(file_name);
    let platform_tags = stem.rsplit('-').next().unwrap_or(stem);
    let mut targets = Vec::new();
    for (os, cpu, libc) in platform_tags.split('.').flat_map(platforms) {
        let target = PlatformAssetTarget {
            os: os.to_string(),
            cpu: cpu.to_string(),
            libc: libc.map(str::to_string),
        };
        if !targets.contains(&target) {
            targets.push(target);
        }
    }
    targets
}

/// An operating system, a CPU and a C library, as a
/// [`PlatformAssetTarget`] names them.
type Platform = (&'static str, &'static str, Option<&'static str>);

/// The platforms one platform tag names.
fn platforms(tag: &str) -> Vec<Platform> {
    let windows_cpu = match tag {
        "win32" => Some("ia32"),
        "win_amd64" => Some("x64"),
        "win_arm64" => Some("arm64"),
        _ => None,
    };
    if let Some(cpu) = windows_cpu {
        return vec![("win32", cpu, None)];
    }
    if tag.starts_with("macosx_") {
        return macos_cpus(tag)
            .iter()
            .map(|cpu| ("darwin", *cpu, None))
            .collect();
    }
    let libc = if tag.starts_with("musllinux_") {
        Some("musl")
    } else if tag.starts_with("manylinux") || tag.starts_with("linux_") {
        None
    } else {
        return Vec::new();
    };
    linux_cpu(tag)
        .map(|cpu| ("linux", cpu, libc))
        .into_iter()
        .collect()
}

/// The CPUs a macOS platform tag ends with, as Node.js names them.
fn macos_cpus(tag: &str) -> &'static [&'static str] {
    if tag.ends_with("_universal2") {
        &["arm64", "x64"]
    } else if tag.ends_with("_arm64") {
        &["arm64"]
    } else if tag.ends_with("_x86_64") {
        &["x64"]
    } else {
        &[]
    }
}

/// The CPU a Linux platform tag ends with, as Node.js names it.
fn linux_cpu(tag: &str) -> Option<&'static str> {
    const CPUS: [(&str, &str); 8] = [
        ("_x86_64", "x64"),
        ("_aarch64", "arm64"),
        ("_i686", "ia32"),
        ("_armv7l", "arm"),
        ("_ppc64le", "ppc64"),
        ("_s390x", "s390x"),
        ("_riscv64", "riscv64"),
        ("_loongarch64", "loong64"),
    ];
    CPUS.iter()
        .find(|(suffix, _)| tag.ends_with(suffix))
        .map(|(_, cpu)| *cpu)
}

#[cfg(test)]
mod tests;
