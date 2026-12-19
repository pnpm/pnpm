//! A tool's environment as `pnpm-lock.yaml` records it, and as the
//! `pylock.toml` model an environment is installed from.

use miette::{
    IntoDiagnostic,
    Result,
    WrapErr,
    bail,
    miette,
};
use pep508_rs::PackageName;
use pnpm_pypi_tool::{
    PypiDistribution,
    PypiEnvironment,
    PypiResolution,
    ResolvedPypiTool,
};
use pnpm_python_resolver::{
    Inputs,
    LockedPackage,
    LockedWheel,
    Lockfile,
    Target,
    ToolMetadata,
};
use ssri::{
    Algorithm,
    Integrity,
};
use std::collections::BTreeMap;

/// The release of `name` that `lock` pins, with everything `lock` installs
/// beside it on any environment it covers, for the Python release series
/// `python`. Fails when `lock` builds a distribution from its source, or
/// installs two releases of one.
pub(super) fn resolved_tool(
    name: &PackageName,
    python: String,
    lock: &Lockfile,
) -> Result<ResolvedPypiTool> {
    let version = lock.packages
        .iter()
        .find(|package| package.name == *name)
        .map(|package| package.version.to_string())
        .ok_or_else(|| miette!("the resolution of Python tool {name} does not install it"))?;
    let mut distributions = Vec::<PypiDistribution>::new();
    for package in &lock.packages {
        let distribution = distribution(name, package)?;
        if let Some(other) = distributions
            .iter()
            .find(|other| other.name == distribution.name)
        {
            bail!(
                "Python tool {name} needs {} at {} on some of the platforms it is locked for \
                 and at {} on others, and pnpm locks one release of a distribution for a tool",
                distribution.name,
                other.version,
                distribution.version,
            );
        }
        distributions.push(distribution);
    }
    Ok(ResolvedPypiTool { version, environment: PypiEnvironment { python, distributions } })
}

fn distribution(tool: &PackageName, package: &LockedPackage) -> Result<PypiDistribution> {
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
            Ok(PypiResolution::new(wheel.name.clone(), wheel.url.clone(), integrity))
        })
        .collect::<Result<_>>()?;
    Ok(PypiDistribution {
        name: package.name.to_string(),
        version: package.version.to_string(),
        wheels,
    })
}

/// The lockfile `target` installs `environment` from: its distributions
/// that pin a wheel `target` installs. `inputs` are those of the install,
/// which no lockfile on disk is compared with.
///
/// The interpreter's markers then select the ones it needs, so a
/// distribution only another platform needs may be among them.
pub(super) fn lockfile(
    environment: &PypiEnvironment,
    inputs: Inputs,
    target: &Target,
) -> Result<Lockfile> {
    let mut packages = Vec::new();
    for distribution in &environment.distributions {
        let package = locked_package(distribution)
            .wrap_err_with(|| {
                format!("read Python package {} in pnpm-lock.yaml", distribution.name)
            })?;
        if package.has_wheel_for(target)? {
            packages.push(package);
        }
    }
    Ok(Lockfile {
        lock_version: "1.0".to_string(),
        created_by: "pnpm".to_string(),
        environments: Vec::new(),
        requires_python: None,
        packages,
        tool: ToolMetadata { pnpm: inputs },
    })
}

fn locked_package(distribution: &PypiDistribution) -> Result<LockedPackage> {
    Ok(LockedPackage {
        name: distribution.name.parse().into_diagnostic()?,
        version: distribution.version.parse().into_diagnostic()?,
        marker: None,
        wheels: distribution.wheels
            .iter()
            .map(locked_wheel)
            .collect::<Result<_>>()?,
        sdist: None,
        directory: None,
        vcs: None,
    })
}

fn locked_wheel(wheel: &PypiResolution) -> Result<LockedWheel> {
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
