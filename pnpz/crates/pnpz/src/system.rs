use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use std::env::consts::{
    ARCH,
    OS,
};

#[derive(Debug, Display, Error, Diagnostic, Clone, Copy, PartialEq, Eq)]
#[display("pnpz has no packages for {ARCH}-{OS}")]
#[diagnostic(code(ERR_PNPZ_UNSUPPORTED_HOST))]
pub struct UnsupportedHostError;

/// The name nixpkgs gives the platform pnpz runs on, such as `x86_64-linux`.
pub fn host_system() -> Result<String, UnsupportedHostError> {
    let os = match OS {
        "linux" => "linux",
        "macos" => "darwin",
        _ => return Err(UnsupportedHostError),
    };
    match ARCH {
        "x86_64" | "aarch64" => Ok(format!("{ARCH}-{os}")),
        _ => Err(UnsupportedHostError),
    }
}

/// Linux on the processor of the system `host`: what an image built on that
/// host runs on unless told otherwise.
#[must_use]
pub fn image_system(host: &str) -> String {
    let processor = host.split_once('-').map_or(host, |(processor, _)| processor);
    format!("{processor}-linux")
}

/// The name image formats give the processor of `system`, or `None` when
/// `system` is not a Linux that an image can be for.
#[must_use]
pub fn image_architecture(system: &str) -> Option<&'static str> {
    match system {
        "x86_64-linux" => Some("amd64"),
        "aarch64-linux" => Some("arm64"),
        _ => None,
    }
}

/// Where a program built for `system` with glibc, and not for a Nix store,
/// expects the dynamic loader, relative to the root directory. `None` when
/// `system` is not a Linux that an image can be for.
#[must_use]
pub fn loader_path(system: &str) -> Option<&'static str> {
    match system {
        "x86_64-linux" => Some("lib64/ld-linux-x86-64.so.2"),
        "aarch64-linux" => Some("lib/ld-linux-aarch64.so.1"),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
