//! The words of release asset names that say a platform or a kind of file.

use crate::platform::Libc;

pub(super) const LINUX: [&str; 1] = ["linux"];
pub(super) const DARWIN: [&str; 4] = ["darwin", "apple", "macos", "osx"];
pub(super) const WINDOWS: [&str; 7] =
    ["windows", "win", "win32", "win64", "msvc", "mingw", "mingw64"];
/// Systems whose names also hold a token of a system pnpm locks a tool for:
/// `aarch64-linux-android`.
pub(super) const OTHER_SYSTEMS: [&str; 13] = [
    "aix",
    "android",
    "freebsd",
    "netbsd",
    "openbsd",
    "dragonfly",
    "illumos",
    "plan9",
    "solaris",
    "ios",
    "wasm",
    "wasi",
    "emscripten",
];
/// Words of a release's installer programs, which are not the tool.
pub(super) const INSTALLERS: [&str; 2] = ["setup", "installer"];
pub(super) const GNU_ABIS: [&str; 9] = [
    "gnu",
    "gnueabi",
    "gnueabihf",
    "gnuabi64",
    "gnuabin32",
    "gnuilp32",
    "gnullvm",
    "gnuspe",
    "gnux32",
];
/// Words of a release's source archives.
pub(super) const SOURCES: [&str; 3] = ["source", "sources", "src"];
pub(super) const AMD64: [&str; 2] = ["amd64", "x64"];
pub(super) const ARM64: [&str; 2] = ["arm64", "aarch64"];
pub(super) const UNIVERSAL: [&str; 3] = ["universal", "universal2", "all"];
pub(super) const OTHER_ARCHITECTURES: [&str; 29] = [
    "x86",
    "i386",
    "i586",
    "i686",
    "386",
    "arm",
    "armv5",
    "armv6",
    "armv7",
    "armv7l",
    "armhf",
    "riscv64",
    "s390x",
    "ppc64le",
    "ppc",
    "ppc64",
    "powerpc",
    "powerpc64",
    "powerpc64le",
    "mips",
    "mipsel",
    "mipsle",
    "mips64",
    "mips64el",
    "mips64le",
    "sparc64",
    "sparcv9",
    "loong64",
    "loongarch64",
];

pub(super) struct Tokens<'a>(pub(super) Vec<&'a str>);

impl<'a> Tokens<'a> {
    /// The words of `text`, which is a [`platform_text`](super::platform_text).
    pub(super) fn of(text: &'a str) -> Self {
        Tokens(
            text.split(|character: char| !character.is_ascii_alphanumeric())
                .filter(|token| !token.is_empty())
                .collect(),
        )
    }
}

impl Tokens<'_> {
    pub(super) fn has_any(&self, names: &[&str]) -> bool {
        self.0
            .iter()
            .any(|token| names.contains(token))
    }

    /// The one system pnpm locks tools for that the name says.
    pub(super) fn system(&self) -> Option<&'static str> {
        if self.has_any(&OTHER_SYSTEMS) {
            return None;
        }
        let systems: Vec<&'static str> =
            [("linux", &LINUX[..]), ("darwin", &DARWIN), ("windows", &WINDOWS)]
                .into_iter()
                .filter(|(_, names)| self.has_any(names))
                .map(|(goos, _)| goos)
                .collect();
        match systems.as_slice() {
            [goos] => Some(goos),
            _ => None,
        }
    }

    /// The architectures a build for `goos` runs on: one, or both for a
    /// universal macOS build.
    pub(super) fn architectures(&self, goos: &str) -> Option<Vec<&'static str>> {
        let goarchs: Vec<&'static str> = [("amd64", &AMD64), ("arm64", &ARM64)]
            .into_iter()
            .filter(|(_, names)| self.has_any(&names[..]))
            .map(|(goarch, _)| goarch)
            .collect();
        if self.has_any(&OTHER_ARCHITECTURES) {
            return None;
        }
        match goarchs.as_slice() {
            [_] => Some(goarchs),
            [_, _] if goos == "darwin" => Some(goarchs),
            [] if goos == "darwin" && self.has_any(&UNIVERSAL) => Some(vec!["amd64", "arm64"]),
            _ => None,
        }
    }

    pub(super) fn libc(&self) -> Option<Libc> {
        let libcs: Vec<Libc> = self.0
            .iter()
            .filter_map(|token| libc_of_word(token))
            .collect();
        if libcs.contains(&Libc::Musl) { Some(Libc::Musl) } else { libcs.first().copied() }
    }
}

/// The C library a word of an asset name says: `musl`, `glibc`, or a GNU
/// ABI of a target triple. `gnuplot` says none.
pub(super) fn libc_of_word(token: &str) -> Option<Libc> {
    match token {
        "musl" => Some(Libc::Musl),
        "glibc" => Some(Libc::Glibc),
        _ if GNU_ABIS.contains(&token) => Some(Libc::Glibc),
        _ => None,
    }
}
