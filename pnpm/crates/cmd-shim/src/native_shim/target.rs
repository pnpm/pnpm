//! What a shim's sidecar records, and how it is written there.

use pnpm_package_name::is_valid_old_npm_package_name;
use std::{
    ffi::{
        OsStr,
        OsString,
    },
    path::PathBuf,
};

const VIRTUAL_TARGET_PREFIX: &str = "pkg:";
const EXECUTABLE_TARGET_PREFIX: &str = "exe:";
const LINKED_TARGET_PREFIX: &str = "link:";
const RUSTUP_TARGET_PREFIX: &str = "rustup:";

/// What a shim runs when the project it is launched in provides nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShimTarget {
    /// The bin file of the globally installed package.
    Installed(PathBuf),
    /// Nothing is installed globally; the shim exists for `package` so a
    /// project pinning or depending on it decides what runs.
    Virtual(String),
    /// An executable no project provides another version of: one that
    /// belongs to no package, or the executable of a package in the bin
    /// directory of the project that installed it. A relative path is
    /// relative to the directory of the shim.
    Executable(PathBuf),
    /// The executable the shim is itself a hard link of, so nothing reads
    /// the record to run it. It marks the link as one pnpm made. A pnpm
    /// executable that finds it runs the target as [`Self::Executable`].
    Linked(PathBuf),
    /// An executable that runs with the rustup pnpm installed in `rustup`:
    /// its proxies first on `PATH`, and its home as the rustup home.
    WithRustup { rustup: PathBuf, target: PathBuf },
}

impl ShimTarget {
    #[must_use]
    pub fn virtual_package(&self) -> Option<&str> {
        match self {
            ShimTarget::Virtual(package) => Some(package),
            ShimTarget::Installed(_)
            | ShimTarget::Executable(_)
            | ShimTarget::Linked(_)
            | ShimTarget::WithRustup { .. } => None,
        }
    }

    /// Whether no project provides another version of the target, so the
    /// shim runs it whatever the settings say.
    #[must_use]
    pub fn belongs_to_no_package(&self) -> bool {
        matches!(
            self,
            ShimTarget::Executable(_) | ShimTarget::Linked(_) | ShimTarget::WithRustup { .. },
        )
    }

    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        match self {
            ShimTarget::Installed(path) => encode_os(path.as_os_str()),
            ShimTarget::Virtual(package) => {
                encode_os(OsStr::new(&format!("{VIRTUAL_TARGET_PREFIX}{package}")))
            }
            ShimTarget::Executable(path) => {
                [encode_os(OsStr::new(EXECUTABLE_TARGET_PREFIX)), encode_os(path.as_os_str())]
                    .concat()
            }
            ShimTarget::Linked(path) => {
                [encode_os(OsStr::new(LINKED_TARGET_PREFIX)), encode_os(path.as_os_str())].concat()
            }
            ShimTarget::WithRustup { rustup, target } => [
                encode_os(OsStr::new(RUSTUP_TARGET_PREFIX)),
                encode_os(rustup.as_os_str()),
                encode_os(OsStr::new("\0")),
                encode_os(target.as_os_str()),
            ]
            .concat(),
        }
    }

    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        // The two paths of a rustup target are split as they were encoded,
        // so a path that is not text is read back as it was written.
        if let Some(paths) =
            bytes.strip_prefix(encode_os(OsStr::new(RUSTUP_TARGET_PREFIX)).as_slice())
        {
            let (rustup, target) = split_at_nul(paths)?;
            return Some(ShimTarget::WithRustup {
                rustup: decode_os(rustup)?.into(),
                target: decode_os(target)?.into(),
            });
        }
        if let Some(path) =
            bytes.strip_prefix(encode_os(OsStr::new(EXECUTABLE_TARGET_PREFIX)).as_slice())
        {
            return Some(ShimTarget::Executable(decode_os(path)?.into()));
        }
        if let Some(path) =
            bytes.strip_prefix(encode_os(OsStr::new(LINKED_TARGET_PREFIX)).as_slice())
        {
            return Some(ShimTarget::Linked(decode_os(path)?.into()));
        }
        let raw = decode_os(bytes)?;
        if let Some(package) = raw
            .to_str()
            .and_then(|raw| raw.strip_prefix(VIRTUAL_TARGET_PREFIX))
        {
            return is_valid_old_npm_package_name(package)
                .then(|| ShimTarget::Virtual(package.to_string()));
        }
        Some(ShimTarget::Installed(PathBuf::from(raw)))
    }

    /// The target a legacy shell shim recorded in its trailer and passes
    /// in its `--shim` invocation.
    #[must_use]
    pub fn from_legacy_marker(value: &str) -> Option<Self> {
        if let Some(package) = value.strip_prefix(VIRTUAL_TARGET_PREFIX) {
            return is_valid_old_npm_package_name(package)
                .then(|| ShimTarget::Virtual(package.to_string()));
        }
        Some(ShimTarget::Installed(PathBuf::from(value)))
    }
}

fn is_nul(character: &[u8]) -> bool {
    character.iter().all(|&byte| byte == 0)
}

/// `encoded` on either side of its first NUL, which no path holds. A
/// character is one byte on Unix and two on Windows.
fn split_at_nul(encoded: &[u8]) -> Option<(&[u8], &[u8])> {
    let width = encode_os(OsStr::new("\0")).len();
    let nul = encoded.chunks(width).position(is_nul)? * width;
    Some((&encoded[..nul], encoded.get(nul + width..)?))
}

#[cfg(any(unix, target_os = "wasi"))]
fn encode_os(value: &OsStr) -> Vec<u8> {
    #[cfg(unix)]
    use std::os::unix::ffi::OsStrExt as _;
    #[cfg(target_os = "wasi")]
    use std::os::wasi::ffi::OsStrExt as _;
    value.as_bytes().to_vec()
}

#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::needless_borrowed_parameters,
        reason = "The Windows twin decodes UTF-16 from a borrow, and both twins share one signature."
    )
)]
#[cfg(any(unix, target_os = "wasi"))]
fn decode_os(bytes: &[u8]) -> Option<OsString> {
    #[cfg(unix)]
    use std::os::unix::ffi::OsStringExt as _;
    #[cfg(target_os = "wasi")]
    use std::os::wasi::ffi::OsStringExt as _;
    Some(OsString::from_vec(bytes.to_vec()))
}

#[cfg(windows)]
fn encode_os(value: &OsStr) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt as _;
    value
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect()
}

#[cfg(windows)]
fn decode_os(bytes: &[u8]) -> Option<OsString> {
    use std::os::windows::ffi::OsStringExt as _;
    let (units, remainder) = bytes.as_chunks::<2>();
    let wide = units
        .iter()
        .map(|&unit| u16::from_le_bytes(unit))
        .collect::<Vec<_>>();
    remainder.is_empty().then(|| OsString::from_wide(&wide))
}
