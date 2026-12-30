use super::{
    AddError,
    AddResolveInputs,
    install::LockedVersions,
    protocol_selector::ProtocolSelector,
    registry::{
        PreviousDeclaration,
        RegistryRequest,
        package_registry,
        parse_explicit_registry_spec,
        project_latest_fallback,
        resolve_explicit_registry_spec,
    },
    specifier::{
        PickedPackage,
        SaveOrigin,
        SaveSpecifier,
    },
};
use node_semver::Version;
use pnpm_lockfile::PkgName;
use pnpm_package_manifest::PackageManifest;
use pnpm_registry::{
    RangeSpecGranularity,
    RangeSpecStyle,
};
use pnpm_resolving_jsr_specifier_parser::parse_jsr_specifier;
use pnpm_resolving_resolver_base::{
    infer_range_spec_style,
    is_valid_semver_range,
};
use std::borrow::Cow;

/// The range operator an add saves a dependency with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveRangeStyle {
    /// The operator for a dependency that declares none.
    Default(RangeSpecStyle),
    /// The operator the command line asks for, which replaces the declared
    /// one.
    Requested(RangeSpecStyle),
}

impl SaveRangeStyle {
    #[must_use]
    pub fn style(self) -> RangeSpecStyle {
        match self {
            Self::Default(style) | Self::Requested(style) => style,
        }
    }

    /// The specifier whose operator the saved one keeps: `declared`, or one
    /// that carries the requested operator in its place. An operator `typed` in
    /// the selector outranks the requested one. A dependency that declares
    /// nothing has no operator to keep or replace.
    pub(super) fn operator_source<'a>(
        self,
        declared: Option<&'a str>,
        typed: Option<&str>,
    ) -> Option<Cow<'a, str>> {
        match self {
            Self::Default(_) => declared.map(Cow::Borrowed),
            Self::Requested(style) => declared.map(|_| {
                let style = typed.and_then(infer_range_spec_style).unwrap_or(style);
                Cow::Owned(format!("{}0.0.0", style.range_prefix()))
            }),
        }
    }
}

/// A declared specifier that resolves to a version of a registry package.
struct DeclaredRange<'a> {
    /// What the specifier holds in front of the range, such as `npm:foo@`.
    prefix: String,
    name: PkgName,
    range: &'a str,
}

impl<'a> DeclaredRange<'a> {
    fn parse(alias: &str, declared: &'a str, inputs: &AddResolveInputs<'_, '_>) -> Option<Self> {
        if let Some(range) =
            declared.strip_prefix("npm:").filter(|rest| is_valid_semver_range(rest))
        {
            return Some(Self { prefix: "npm:".to_string(), name: alias.parse().ok()?, range });
        }
        let config = inputs.add.config;
        let (name, range) = if declared.starts_with("jsr:") {
            let jsr = parse_jsr_specifier(declared, Some(alias)).ok()??;
            (jsr.npm_pkg_name, jsr.version_selector)
        } else if let Some(ProtocolSelector::Npm { name, spec }) =
            ProtocolSelector::parse(declared).ok()?
        {
            (name, spec)
        } else {
            let registry = package_registry(config, alias);
            parse_explicit_registry_spec(alias, declared, &registry)?;
            return Some(Self {
                prefix: String::new(),
                name: alias.parse().ok()?,
                range: declared,
            });
        };
        let name = name.parse().ok()?;
        let Some(prefix) = range
            .filter(|range| !range.is_empty())
            .and_then(|range| declared.strip_suffix(range.as_str()))
        else {
            let target = declared.trim_end_matches('@');
            let separator = if target.ends_with(':') { "" } else { "@" };
            let prefix = format!("{target}{separator}");
            return Some(Self { prefix, name, range: config.default_tag() });
        };
        Some(Self { prefix: prefix.to_string(), name, range: &declared[prefix.len()..] })
    }

    /// Whether the range is already written with the operator of `style`. A
    /// partial version such as `1.x` allows what an operator does, but is
    /// written with none and names no exact version.
    fn is_written_with(&self, style: RangeSpecStyle) -> bool {
        infer_range_spec_style(self.range) == Some(style)
            && self.range
                .strip_prefix(style.range_prefix())
                .is_some_and(|version| {
                    style.granularity() != RangeSpecGranularity::Patch
                        || version
                            .trim()
                            .parse::<Version>()
                            .is_ok()
                })
    }
}

/// What a re-add of `alias` that names no version saves over `declared`: the
/// specifier as declared, unless the command line asks for another operator.
/// The version is then the locked one, or the one `declared` resolves to when
/// the lockfile does not hold it.
pub(super) async fn redeclared_specifier(
    alias: &str,
    declared: &str,
    manifest: &PackageManifest,
    inputs: &AddResolveInputs<'_, '_>,
) -> Result<SaveSpecifier, AddError> {
    let SaveRangeStyle::Requested(style) = inputs.add.range_spec_style else {
        return Ok(declared.to_string().into());
    };
    let Some(DeclaredRange { prefix, name, range }) = DeclaredRange::parse(alias, declared, inputs)
        .filter(|declared| !declared.is_written_with(style))
    else {
        return Ok(declared.to_string().into());
    };
    let version = match locked_version(alias, &name, declared, manifest, inputs) {
        Some(version) => Some(version),
        None => resolve_declared_range(alias, declared, (&name, range), manifest, inputs).await?,
    };
    let Some(version) = version else {
        return Ok(declared.to_string().into());
    };
    Ok(SaveSpecifier {
        origin: SaveOrigin::Other,
        specifier: format!("{prefix}{}{version}", style.range_prefix()),
        picked: Some(PickedPackage { name: name.to_string(), version: version.to_string() }),
    })
}

/// The version of package `name` that `range`, taken from the `declared`
/// specifier of `alias`, resolves to.
async fn resolve_declared_range(
    alias: &str,
    declared: &str,
    (name, range): (&PkgName, &str),
    manifest: &PackageManifest,
    inputs: &AddResolveInputs<'_, '_>,
) -> Result<Option<Version>, AddError> {
    let name = name.to_string();
    let latest_fallback = project_latest_fallback((alias, &name), Some(declared), manifest, inputs);
    let previous = PreviousDeclaration { specifier: None, latest_fallback };
    let request = if declared.starts_with("jsr:") {
        RegistryRequest::jsr(&name, range)
    } else {
        RegistryRequest::checked(&name, range, inputs)?
    };
    let picked = resolve_explicit_registry_spec(request, previous, manifest, inputs).await?;
    Ok(picked.map(|picked| picked.version.parse().expect("picked versions are valid")))
}

/// The version of package `name` the project locks for `alias`, when it was
/// locked for the `declared` specifier.
fn locked_version(
    alias: &str,
    name: &PkgName,
    declared: &str,
    manifest: &PackageManifest,
    inputs: &AddResolveInputs<'_, '_>,
) -> Option<Version> {
    let manifest_dir = manifest
        .path()
        .parent()
        .expect("manifest path always has a parent dir");
    let alias = alias.parse::<PkgName>().ok()?;
    LockedVersions::of(inputs.add.lockfile.document, inputs.add.config, manifest_dir)
        .version_locked_for(&alias, name, declared)
        .cloned()
}
