//! Checks a package's wanted `os` / `cpu` / `libc` against the host.

use crate::supported_architectures::{
    ArchitectureAxes,
    SupportedArchitectures,
    platform::{
        NamedPlatform,
        SupportedPlatform,
    },
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use serde::Serialize;

/// Wanted platform triple as declared by a package's manifest
/// (`os`, `cpu`, `libc`). Each is optional; absent means "any".
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct WantedPlatform {
    pub os: Option<Vec<String>>,
    pub cpu: Option<Vec<String>>,
    pub libc: Option<Vec<String>>,
}

/// Borrow-only view of [`WantedPlatform`] used by [`check_platform`]
/// on the install hot path. Lets the caller pass `manifest.os.as_deref()`
/// (etc.) directly without cloning the manifest's owned `Vec<String>`s
/// into a fresh [`WantedPlatform`] per snapshot. The owned form is
/// only materialised inside [`check_platform`] when an error is
/// produced (for diagnostic display).
///
/// `Copy` so the recursive / per-snapshot call sites don't need an
/// extra reference layer; all three fields are already references.
#[derive(Debug, Default, Clone, Copy)]
pub struct WantedPlatformRef<'a> {
    pub os: Option<&'a [String]>,
    pub cpu: Option<&'a [String]>,
    pub libc: Option<&'a [String]>,
}

/// Current host platform triple, as reported (or overridden by
/// `supported_architectures`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Platform {
    pub os: Vec<String>,
    pub cpu: Vec<String>,
    pub libc: Vec<String>,
}

/// Error returned by [`check_platform`] when no entry in the host
/// triple satisfies a wanted list. Wire-compatible with pnpm's
/// `ERR_PNPM_UNSUPPORTED_PLATFORM` (same code, same message shape).
#[derive(Debug, Display, Error, Diagnostic, Clone, PartialEq, Eq)]
#[display("Unsupported platform for {package_id}: wanted {wanted_json} (current: {current_json})")]
#[diagnostic(code(ERR_PNPM_UNSUPPORTED_PLATFORM))]
pub struct UnsupportedPlatformError {
    pub package_id: String,
    pub wanted: WantedPlatform,
    pub current: Platform,
    wanted_json: String,
    current_json: String,
}

impl UnsupportedPlatformError {
    /// The error for a host, given as its `[os, cpu, libc]`, that cannot run
    /// a package wanting `wanted`.
    #[must_use]
    pub fn for_host(
        package_id: String,
        wanted: WantedPlatform,
        [os, cpu, libc]: [&str; 3],
    ) -> Self {
        let current = Platform {
            os: vec![os.to_string()],
            cpu: vec![cpu.to_string()],
            libc: vec![libc.to_string()],
        };
        Self::new(package_id, wanted, current)
    }

    fn new(package_id: String, wanted: WantedPlatform, current: Platform) -> Self {
        let wanted_json = wanted_json(&wanted);
        let current_json = current_json(&current);
        Self { package_id, wanted, current, wanted_json, current_json }
    }
}

fn wanted_json(wanted: &WantedPlatform) -> String {
    // Match the `JSON.stringify(wanted)` shape: only the fields
    // actually set appear, and each is a JSON array.
    let mut parts = Vec::new();
    if let Some(os) = &wanted.os {
        parts.push(format!(r#""os":{}"#, json_string_array(os)));
    }
    if let Some(cpu) = &wanted.cpu {
        parts.push(format!(r#""cpu":{}"#, json_string_array(cpu)));
    }
    if let Some(libc) = &wanted.libc {
        parts.push(format!(r#""libc":{}"#, json_string_array(libc)));
    }
    format!("{{{}}}", parts.join(","))
}

fn current_json(current: &Platform) -> String {
    // The current platform is `{ os, cpu, libc }` with single strings,
    // not arrays.
    fn single(values: &[String]) -> String {
        values
            .first()
            .cloned()
            .unwrap_or_default()
    }
    format!(
        r#"{{"os":{:?},"cpu":{:?},"libc":{:?}}}"#,
        single(&current.os),
        single(&current.cpu),
        single(&current.libc),
    )
}

fn json_string_array(values: &[String]) -> String {
    let joined: Vec<String> = values
        .iter()
        .map(|s| format!("{s:?}"))
        .collect();
    format!("[{}]", joined.join(","))
}

/// Evaluate a package's `os` / `cpu` / `libc` against the host.
///
/// Returns `None` when the package is compatible, or
/// `Some(UnsupportedPlatformError)` when any constraint rejects the
/// host. Negation entries (`!foo`) and the special `any` sentinel are
/// honored.
///
/// `supported` substitutes for `['current']`: per axis when it names the
/// axes, and as a whole when it names the platforms themselves.
///
/// `current_os`, `current_cpu`, and `current_libc` are passed in
/// rather than read from the environment so this function stays
/// testable.
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::needless_borrowed_parameters,
        reason = "the id is copied only for an unsupported platform; a supported one returns first"
    )
)]
pub fn check_platform(
    package_id: &str,
    wanted: WantedPlatformRef<'_>,
    supported: Option<&SupportedArchitectures>,
    current_os: &str,
    current_cpu: &str,
    current_libc: &str,
) -> Option<UnsupportedPlatformError> {
    if platform_is_supported(wanted, supported, current_os, current_cpu, current_libc) {
        return None;
    }

    let owned_wanted = WantedPlatform {
        os: wanted.os.map(<[String]>::to_vec),
        cpu: wanted.cpu.map(<[String]>::to_vec),
        libc: wanted.libc.map(<[String]>::to_vec),
    };
    Some(UnsupportedPlatformError::for_host(
        package_id.to_string(),
        owned_wanted,
        [current_os, current_cpu, current_libc],
    ))
}

#[must_use]
pub fn platform_is_supported(
    wanted: WantedPlatformRef<'_>,
    supported: Option<&SupportedArchitectures>,
    current_os: &str,
    current_cpu: &str,
    current_libc: &str,
) -> bool {
    match supported {
        Some(SupportedArchitectures::Policy(policy)) => policy.fetch
            .as_deref()
            .unwrap_or(&[SupportedPlatform::Current])
            .iter()
            .any(|platform| {
                platform_allows(platform, wanted, current_os, current_cpu, current_libc)
            }),
        Some(SupportedArchitectures::Platforms(platforms)) => platforms
            .iter()
            .any(|platform| {
                platform_allows(platform, wanted, current_os, current_cpu, current_libc)
            }),
        Some(SupportedArchitectures::Axes(axes)) => {
            axes_allow(Some(axes), wanted, current_os, current_cpu, current_libc)
        }
        None => axes_allow(None, wanted, current_os, current_cpu, current_libc),
    }
}

/// Whether one platform of a platform list takes the package.
fn platform_allows(
    platform: &SupportedPlatform,
    wanted: WantedPlatformRef<'_>,
    current_os: &str,
    current_cpu: &str,
    current_libc: &str,
) -> bool {
    match platform {
        SupportedPlatform::Current => {
            axes_allow(None, wanted, current_os, current_cpu, current_libc)
        }
        SupportedPlatform::Named(named) => named_platform_allows(named, wanted),
    }
}

/// Whether a platform named outright takes the package. Every axis is
/// judged against that one platform's own value, so the package is taken
/// only where the whole platform suits it, rather than where each axis
/// suits it on its own. A platform that has no C library places no
/// constraint on one.
fn named_platform_allows(platform: &NamedPlatform, wanted: WantedPlatformRef<'_>) -> bool {
    wanted.os.is_none_or(|wanted_os| axis_is_supported(platform.os(), None, wanted_os))
        && wanted.cpu.is_none_or(|wanted_cpu| axis_is_supported(platform.cpu(), None, wanted_cpu))
        && wanted.libc.is_none_or(|wanted_libc| {
            platform.libc().is_none_or(|libc| axis_is_supported(libc, None, wanted_libc))
        })
}

fn axes_allow(
    supported: Option<&ArchitectureAxes>,
    wanted: WantedPlatformRef<'_>,
    current_os: &str,
    current_cpu: &str,
    current_libc: &str,
) -> bool {
    wanted.os.is_none_or(|wanted_os| {
        axis_is_supported(
            current_os,
            supported.and_then(|supported| supported.os.as_deref()),
            wanted_os,
        )
    }) && wanted.cpu.is_none_or(|wanted_cpu| {
        axis_is_supported(
            current_cpu,
            supported.and_then(|supported| supported.cpu.as_deref()),
            wanted_cpu,
        )
    }) && wanted.libc.is_none_or(|wanted_libc| {
        current_libc == "unknown"
            || axis_is_supported(
                current_libc,
                supported.and_then(|supported| supported.libc.as_deref()),
                wanted_libc,
            )
    })
}

fn axis_is_supported(current: &str, supported: Option<&[String]>, wanted: &[String]) -> bool {
    if wanted.len() == 1 && wanted[0] == "any" {
        return true;
    }
    let Some(matched) = axis_match(current, supported, wanted) else {
        return false;
    };
    matched
        || wanted
            .iter()
            .all(|entry| entry.starts_with('!'))
}

/// Whether any value the package declares for this axis matched what is
/// wanted, or `None` when one was explicitly rejected by a `!value` entry.
///
/// A package that declares nothing for the axis is judged on the running
/// platform's own value.
fn axis_match(current: &str, supported: Option<&[String]>, wanted: &[String]) -> Option<bool> {
    let Some(supported) = supported else {
        return match platform_value_match(current, wanted) {
            PlatformValueMatch::Rejected => None,
            PlatformValueMatch::Matched => Some(true),
            PlatformValueMatch::NoMatch => Some(false),
        };
    };
    let mut matched = false;
    for value in supported {
        let value = if value == "current" { current } else { value };
        match platform_value_match(value, wanted) {
            PlatformValueMatch::Rejected => return None,
            PlatformValueMatch::Matched => matched = true,
            PlatformValueMatch::NoMatch => {}
        }
    }
    Some(matched)
}

enum PlatformValueMatch {
    Rejected,
    Matched,
    NoMatch,
}

/// A `!value` entry rejects `value` wherever it appears in `wanted`, even
/// after an entry that names `value` outright.
fn platform_value_match(value: &str, wanted: &[String]) -> PlatformValueMatch {
    if wanted
        .iter()
        .any(|entry| entry.strip_prefix('!') == Some(value))
    {
        return PlatformValueMatch::Rejected;
    }
    if wanted
        .iter()
        .any(|entry| entry == value)
    {
        return PlatformValueMatch::Matched;
    }
    PlatformValueMatch::NoMatch
}
