//! The platforms a tool is locked for, in the registry's names and in the
//! lockfile's.

use serde_json::{
    Map,
    Value,
};

use crate::entry::Entry;

/// The C library a Linux program is built for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Libc {
    Glibc,
    Musl,
}

impl Libc {
    /// The name the registry and the lockfile use.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Glibc => "glibc",
            Self::Musl => "musl",
        }
    }
}

/// One platform, in the registry's names: `GOOS` and `GOARCH`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub goos: &'static str,
    pub goarch: &'static str,
    /// Set only for a tool whose entry tells the C libraries apart.
    pub libc: Option<Libc>,
}

/// The platforms pnpm locks a tool for.
pub const PLATFORMS: [(&str, &str); 6] = [
    ("linux", "amd64"),
    ("linux", "arm64"),
    ("darwin", "amd64"),
    ("darwin", "arm64"),
    ("windows", "amd64"),
    ("windows", "arm64"),
];

/// Every target of `entry`: each platform once, and Linux once per C library
/// when the entry tells them apart.
#[must_use]
pub fn targets(entry: &Entry) -> Vec<Target> {
    let names_libc = entry.names_libc();
    PLATFORMS
        .into_iter()
        .flat_map(|(goos, goarch)| {
            let libcs: &[Option<Libc>] = if names_libc && goos == "linux" {
                &[Some(Libc::Glibc), Some(Libc::Musl)]
            } else {
                &[None]
            };
            libcs
                .iter()
                .map(move |libc| Target { goos, goarch, libc: *libc })
        })
        .collect()
}

impl Target {
    /// The operating system as the lockfile names it.
    #[must_use]
    pub fn os(&self) -> &'static str {
        if self.goos == "windows" { "win32" } else { self.goos }
    }

    /// The architecture as the lockfile names it.
    #[must_use]
    pub fn cpu(&self) -> &'static str {
        if self.goarch == "amd64" { "x64" } else { self.goarch }
    }

    /// The fields of `entry` that apply to this target: the first item of
    /// `overrides` that names the target replaces the fields it sets.
    #[must_use]
    pub fn fields_of(&self, entry: &Entry) -> Entry {
        entry.with_first_override(|item| self.is_named_by(item))
    }

    /// Whether an item of `overrides` applies to this target. A condition
    /// the item leaves out holds.
    #[must_use]
    pub fn is_named_by(&self, item: &Map<String, Value>) -> bool {
        let text = |field: &str| item.get(field).and_then(Value::as_str);
        text("goos").is_none_or(|goos| goos == self.goos)
            && text("goarch").is_none_or(|goarch| goarch == self.goarch)
            && item
                .get("envs")
                .is_none_or(|envs| self.is_in(envs, self.goarch))
            && item
                .get("variants")
                .is_none_or(|variants| self.has_variants(variants))
    }

    /// Whether a list of environments holds this target, taking its
    /// architecture to be `goarch`. An environment is an operating system,
    /// an architecture, `<system>/<architecture>`, or `all`.
    fn is_in(&self, environments: &Value, goarch: &str) -> bool {
        let pair = format!("{}/{goarch}", self.goos);
        environments
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .any(|name| name == self.goos || name == goarch || name == pair || name == "all")
    }

    fn has_variants(&self, variants: &Value) -> bool {
        let libc = self.libc.map(Libc::as_str);
        variants
            .as_array()
            .into_iter()
            .flatten()
            .all(|variant| {
                let key = variant.get("key").and_then(Value::as_str);
                key == Some("libc") && variant.get("value").and_then(Value::as_str) == libc
            })
    }

    /// Whether `entry` runs this target's programs through the emulation of
    /// amd64 that macOS and Windows have on arm64.
    #[must_use]
    pub fn is_emulated(&self, entry: &Entry) -> bool {
        self.goarch == "arm64"
            && match self.goos {
                "darwin" => entry.flag("rosetta2"),
                "windows" => entry.flag("windows_arm_emulation"),
                _ => false,
            }
    }

    /// The architecture `entry`'s asset for this target is built for.
    #[must_use]
    pub fn asset_goarch(&self, entry: &Entry) -> &'static str {
        if self.is_emulated(entry) { "amd64" } else { self.goarch }
    }

    /// Whether `entry` lists this target in `supported_envs`. An entry
    /// without the field supports every target.
    #[must_use]
    pub fn is_supported_by(&self, entry: &Entry) -> bool {
        let Some(environments) = entry.value("supported_envs") else {
            return true;
        };
        self.is_in(environments, self.goarch)
            || (self.is_emulated(entry) && self.is_in(environments, "amd64"))
    }
}

#[cfg(test)]
mod tests;
