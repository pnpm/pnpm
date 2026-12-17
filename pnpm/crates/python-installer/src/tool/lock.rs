//! A tool's resolution as `pnpm-lock.yaml` records it, and as the
//! `pylock.toml` model an environment is installed from.

use crate::host::Interpreter;
use miette::{
    IntoDiagnostic,
    Result,
    WrapErr,
    bail,
    miette,
};
use pep508_rs::PackageName;
use pnpm_pypi_tool::{
    PypiPackage,
    PypiResolution,
    PypiWheel,
    ResolvedPypiTool,
};
use pnpm_python_resolver::{
    Inputs,
    LockedPackage,
    LockedWheel,
    Lockfile,
    ToolMetadata,
};
use ssri::{
    Algorithm,
    Integrity,
};
use std::collections::BTreeMap;

/// The release of `name` that `lock` pins, with everything `lock` installs
/// beside it. Fails when `lock` builds a distribution from its source.
pub(super) fn resolved_tool(
    name: &PackageName,
    interpreter: &Interpreter,
    lock: Lockfile,
) -> Result<ResolvedPypiTool> {
    let version = lock.packages
        .iter()
        .find(|package| package.name == *name)
        .map(|package| package.version.to_string())
        .ok_or_else(|| miette!("the resolution of Python tool {name} does not install it"))?;
    let resolution = PypiResolution {
        python: interpreter.target.environment.python_version().to_string(),
        packages: locked_packages(name, &lock)?,
        environments: lock.environments,
    };
    Ok(ResolvedPypiTool { version, resolution })
}

/// What `lock` installs, as the resolution of the tool `name` records it.
pub(super) fn locked_packages(name: &PackageName, lock: &Lockfile) -> Result<Vec<PypiPackage>> {
    lock.packages
        .iter()
        .map(|package| locked_package(name, package))
        .collect()
}

fn locked_package(tool: &PackageName, package: &LockedPackage) -> Result<PypiPackage> {
    if package.wheels.is_empty()
        || package.sdist.is_some()
        || package.directory.is_some()
        || package.vcs.is_some()
    {
        bail!(
            "Python tool {tool} needs {} {} built from its source, and pnpm installs a tool from wheels only",
            package.name,
            package.version,
        );
    }
    let wheels = package.wheels
        .iter()
        .map(|wheel| {
            let digest = wheel.hashes
                .get("sha256")
                .ok_or_else(|| miette!("Python wheel {} has no SHA-256 digest", wheel.name))?;
            let integrity = Integrity::from_hex(digest, Algorithm::Sha256)
                .into_diagnostic()
                .wrap_err_with(|| format!("read the SHA-256 digest of {}", wheel.name))?;
            Ok(PypiWheel::new(wheel.name.clone(), wheel.url.clone(), integrity))
        })
        .collect::<Result<_>>()?;
    Ok(PypiPackage {
        name: package.name.to_string(),
        version: package.version.to_string(),
        marker: package.marker.clone(),
        wheels,
    })
}

/// The lockfile an environment of `resolution` is installed from. `inputs`
/// are those of the install, which no lockfile on disk is compared with.
pub(super) fn lockfile(resolution: &PypiResolution, inputs: Inputs) -> Result<Lockfile> {
    let packages = resolution.packages
        .iter()
        .map(|package| {
            let context = || format!("read Python package {} in pnpm-lock.yaml", package.name);
            Ok(LockedPackage {
                name: package.name
                    .parse()
                    .into_diagnostic()
                    .wrap_err_with(context)?,
                version: package.version
                    .parse()
                    .into_diagnostic()
                    .wrap_err_with(context)?,
                marker: package.marker.clone(),
                wheels: package.wheels
                    .iter()
                    .map(locked_wheel)
                    .collect::<Result<_>>()
                    .wrap_err_with(context)?,
                sdist: None,
                directory: None,
                vcs: None,
            })
        })
        .collect::<Result<_>>()?;
    Ok(Lockfile {
        lock_version: "1.0".to_string(),
        created_by: "pnpm".to_string(),
        environments: resolution.environments.clone(),
        requires_python: None,
        packages,
        tool: ToolMetadata { pnpm: inputs },
    })
}

fn locked_wheel(wheel: &PypiWheel) -> Result<LockedWheel> {
    let digest = wheel.integrity.hashes
        .iter()
        .find(|hash| hash.algorithm == Algorithm::Sha256)
        .map(|hash| Integrity { hashes: vec![hash.clone()] }.to_hex().1)
        .ok_or_else(|| {
            let file_name = wheel.file_name();
            miette!("wheel {file_name} has no SHA-256 checksum")
        })?;
    Ok(LockedWheel {
        name: wheel.file_name().to_string(),
        url: wheel.url.clone(),
        hashes: BTreeMap::from([("sha256".to_string(), digest)]),
    })
}
