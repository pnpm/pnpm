use super::{
    AddError,
    AddResolveInputs,
    install::LockedVersions,
    protocol_selector::ProtocolSelector,
    registry::{
        PreviousDeclaration,
        package_registry,
        parse_explicit_registry_spec,
        project_latest_fallback,
    },
    specifier::{
        PickedPackage,
        SaveSpecifier,
        explicit_registry_save_specifier,
    },
};
use node_semver::Version;
use pnpm_lockfile::PkgName;
use pnpm_package_manifest::PackageManifest;
use pnpm_registry::RangeSpecStyle;
use pnpm_resolving_jsr_specifier_parser::parse_jsr_specifier;
use pnpm_resolving_npm_resolver::{
    calc_version_range,
    infer_range_spec_style,
};
use pnpm_resolving_resolver_base::is_valid_semver_range;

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

    /// `declared`, when its operator outranks [`Self::style`].
    pub(super) fn outranking_specifier(self, declared: Option<&str>) -> Option<&str> {
        match self {
            Self::Default(_) => declared,
            Self::Requested(_) => None,
        }
    }
}

/// A declared specifier that resolves to a version of a registry package.
struct DeclaredRange<'a> {
    /// What the specifier holds in front of the range, such as `npm:foo@`.
    prefix: String,
    name: String,
    range: &'a str,
}

impl<'a> DeclaredRange<'a> {
    fn parse(alias: &str, declared: &'a str, inputs: &AddResolveInputs<'_, '_>) -> Option<Self> {
        let config = inputs.add.config;
        if let Some(range) =
            declared.strip_prefix("npm:").filter(|rest| is_valid_semver_range(rest))
        {
            return Some(Self { prefix: "npm:".to_string(), name: alias.to_string(), range });
        }
        let registry = package_registry(config, alias);
        if parse_explicit_registry_spec(alias, declared, &registry).is_some() {
            return Some(Self { prefix: String::new(), name: alias.to_string(), range: declared });
        }
        let (name, range) = if declared.starts_with("jsr:") {
            let jsr = parse_jsr_specifier(declared, Some(alias)).ok()??;
            (jsr.npm_pkg_name, jsr.version_selector)
        } else {
            match ProtocolSelector::parse(declared).ok()?? {
                ProtocolSelector::Npm { name, spec } => (name, spec),
                _ => return None,
            }
        };
        let Some(prefix) = range
            .filter(|range| !range.is_empty())
            .and_then(|range| declared.strip_suffix(range.as_str()))
        else {
            let prefix = format!("{}@", declared.trim_end_matches('@'));
            return Some(Self { prefix, name, range: config.default_tag() });
        };
        Some(Self { prefix: prefix.to_string(), name, range: &declared[prefix.len()..] })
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
    else {
        return Ok(declared.to_string().into());
    };
    if infer_range_spec_style(range) == Some(style) {
        return Ok(declared.to_string().into());
    }
    let version = match locked_version(alias, &name, declared, manifest, inputs) {
        Some(version) => Some(version),
        None => resolve_declared_range(alias, declared, (&name, range), manifest, inputs).await?,
    };
    let Some(version) = version else {
        return Ok(declared.to_string().into());
    };
    Ok(SaveSpecifier {
        specifier: format!("{prefix}{}", calc_version_range(&version, None, None, style)),
        picked: Some(PickedPackage { name, version: version.to_string() }),
    })
}

/// The version of package `name` that `range`, taken from the `declared`
/// specifier of `alias`, resolves to.
async fn resolve_declared_range(
    alias: &str,
    declared: &str,
    (name, range): (&str, &str),
    manifest: &PackageManifest,
    inputs: &AddResolveInputs<'_, '_>,
) -> Result<Option<Version>, AddError> {
    let latest_fallback = project_latest_fallback((alias, name), Some(declared), manifest, inputs);
    let previous = PreviousDeclaration { specifier: None, latest_fallback };
    let resolved = explicit_registry_save_specifier(name, range, previous, manifest, inputs).await?;
    Ok(resolved.picked.map(|picked| picked.version.parse().expect("picked versions are valid")))
}

/// The version of package `name` the project locks for `alias`, when it was
/// locked for the `declared` specifier.
fn locked_version(
    alias: &str,
    name: &str,
    declared: &str,
    manifest: &PackageManifest,
    inputs: &AddResolveInputs<'_, '_>,
) -> Option<Version> {
    let manifest_dir = manifest
        .path()
        .parent()
        .expect("manifest path always has a parent dir");
    let alias = alias.parse::<PkgName>().ok()?;
    let name = name.parse::<PkgName>().ok()?;
    LockedVersions::of(inputs.add.lockfile.document, inputs.add.config, manifest_dir)
        .version_locked_for(&alias, &name, declared)
        .cloned()
}
