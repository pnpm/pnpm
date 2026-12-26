use super::{
    Ecosystem,
    RegistryConfigError,
};
use pnpr_package_name::CanonicalPackageName;
use pnpr_package_pattern::{
    Namespace,
    Scope,
    Shape,
    split_namespace,
    split_scoped_name,
};
use std::fmt;

/// A package-name pattern: one member of a concrete registry's declared
/// namespace.
///
/// Deliberately a small, **decidable** language so [`Self::covers`] can decide
/// statically whether one pattern matches a superset of another, the property
/// [`crate::Registries::validate`] relies on to detect shadowed sources. A general glob
/// (`wax`) would make coverage undecidable, so registry patterns are restricted
/// to these four shapes; an unrecognized wildcard is a parse error rather than
/// a silently-narrowing literal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackagePattern {
    /// `**`: every package name.
    All,
    /// `@*/*`: every scoped package, any scope.
    AnyScoped,
    /// `@<scope>/*`: every package in one scope. Stores the scope without its
    /// leading `@`.
    Scope(Scope),
    /// `<namespace>/*`: every image repository under one leading path
    /// component. One component only, so two namespace patterns are either
    /// equal or disjoint and the specificity chain stays strict.
    Namespace(Namespace),
    /// A literal package name (`foo`, `@scope/foo`, or `namespace/image`).
    Exact(String),
}

impl PackagePattern {
    /// Parse a registry pattern. `**` claims everything in any ecosystem; the
    /// wildcard shape below it is the one that ecosystem's names can carry,
    /// and everything else must be a well-formed name.
    ///
    /// An unsupported glob, or a typo like `@acme` meaning `@acme/*`, fails
    /// loudly rather than being read as a literal name that silently never
    /// matches and lets the scope land on a later router source.
    pub fn parse(pattern: &str, ecosystem: Ecosystem) -> Result<Self, RegistryConfigError> {
        if pattern.is_empty() {
            return Err(invalid_pattern(pattern.to_owned(), ecosystem));
        }
        if pattern == "**" {
            return Ok(PackagePattern::All);
        }
        match ecosystem {
            Ecosystem::Npm => Self::parse_scoped_pattern(pattern),
            Ecosystem::Oci => Self::parse_image_pattern(pattern),
            Ecosystem::Maven => Self::parse_maven_pattern(pattern),
            // A crate or project name is one flat token with no namespace in
            // it, so an exact name is the only claim below `**`. A scoped
            // shape here would be a claim no name of this ecosystem could
            // ever match.
            Ecosystem::Cargo | Ecosystem::Pypi | Ecosystem::Files => {
                Self::parse_exact(pattern, ecosystem)
            }
        }
    }

    /// The npm shapes: `@*/*` for every scoped name, `@<scope>/*` for one
    /// scope, or a literal name.
    pub(super) fn parse_scoped_pattern(pattern: &str) -> Result<Self, RegistryConfigError> {
        if pattern == "@*/*" {
            return Ok(PackagePattern::AnyScoped);
        }
        if let Some(scope) = pattern
            .strip_prefix('@')
            .and_then(|rest| rest.strip_suffix("/*"))
        {
            // A wildcard inside the scope is an unsupported glob; a scope
            // that request parsing would reject (`@.acme`, `@..`, a
            // separator) is a claim no valid package name can ever match.
            if scope.contains('*') {
                return Err(invalid_pattern(pattern.to_owned(), Ecosystem::Npm));
            }
            if !pnpr_package_name::is_safe_path_segment(scope) {
                return Err(RegistryConfigError::ScopePatternNotAScope {
                    pattern: pattern.to_string(),
                });
            }
            return Scope::new(scope.to_string())
                .map(PackagePattern::Scope)
                .ok_or_else(|| RegistryConfigError::ScopePatternNotAScope {
                    pattern: pattern.to_string(),
                });
        }
        Self::parse_exact(pattern, Ecosystem::Npm)
    }

    /// The image-repository shapes: `<namespace>/*` for one leading path
    /// component, or a literal repository name. An image name carries no `@`,
    /// so npm's scoped shapes are not reachable here.
    pub(super) fn parse_image_pattern(pattern: &str) -> Result<Self, RegistryConfigError> {
        let Some(namespace) = pattern.strip_suffix("/*") else {
            return Self::parse_exact(pattern, Ecosystem::Oci);
        };
        if namespace.contains('*') || namespace.contains('/') {
            return Err(invalid_pattern(pattern.to_owned(), Ecosystem::Oci));
        }
        pnpr_package_name::canonicalize_oci_name(namespace)
            .ok()
            .and_then(Namespace::new)
            .map(PackagePattern::Namespace)
            .ok_or_else(|| RegistryConfigError::NamespacePatternNotANamespace {
                pattern: pattern.to_string(),
            })
    }

    /// The Maven shapes: `<groupId>/*` for one groupId, or a literal
    /// `<groupId>/<artifactId>` coordinate.
    pub(super) fn parse_maven_pattern(pattern: &str) -> Result<Self, RegistryConfigError> {
        let Some(group_id) = pattern.strip_suffix("/*") else {
            return Self::parse_exact(pattern, Ecosystem::Maven);
        };
        if group_id.contains('*') || group_id.contains('/') {
            return Err(invalid_pattern(pattern.to_owned(), Ecosystem::Maven));
        }
        pnpr_package_name::validate_maven_group_id(group_id)
            .ok()
            .and_then(|()| Namespace::new(group_id.to_string()))
            .map(PackagePattern::Namespace)
            .ok_or_else(|| RegistryConfigError::NamespacePatternNotANamespace {
                pattern: pattern.to_string(),
            })
    }

    /// A literal name, canonicalized the way a request for it will be.
    pub(super) fn parse_exact(
        pattern: &str,
        ecosystem: Ecosystem,
    ) -> Result<Self, RegistryConfigError> {
        if pattern.contains('*') {
            return Err(invalid_pattern(pattern.to_owned(), ecosystem));
        }
        CanonicalPackageName::parse(pattern, ecosystem)
            .map(|name| PackagePattern::Exact(name.as_str().to_string()))
            .map_err(|_| RegistryConfigError::ExactPatternNotAName {
                pattern: pattern.to_string(),
                ecosystem,
            })
    }

    /// How specific this pattern is: an exact name beats `@scope/*` beats
    /// `@*/*` beats `**`. For any one package name, the patterns that can
    /// match it form a strict chain (at most one per tier can exist in a
    /// duplicate-free set) so most-specific-match selection is total and
    /// order-free. That is what lets a registry's `packages:` map be a YAML
    /// mapping whose key order carries no meaning.
    #[must_use]
    pub fn specificity(&self) -> u8 {
        match self {
            PackagePattern::All => 0,
            PackagePattern::AnyScoped => 1,
            PackagePattern::Scope(_) | PackagePattern::Namespace(_) => 2,
            PackagePattern::Exact(_) => 3,
        }
    }

    /// The scope of a well-formed scoped package name (`@acme/foo` →
    /// `acme`), without its leading `@`; `None` for an unscoped or
    /// malformed name. The scope-tier key a specificity lookup consults.
    #[must_use]
    pub fn scope_of(package: &str) -> Option<&str> {
        split_scoped_name(package).map(|(scope, _)| scope)
    }

    /// The leading path component of a multi-component image repository name
    /// (`acme/app` → `acme`); `None` for a single-component name. The
    /// namespace-tier key a specificity lookup consults.
    #[must_use]
    pub fn namespace_of(package: &str) -> Option<&str> {
        split_namespace(package)
    }

    /// Whether this pattern matches `package`.
    #[must_use]
    pub fn matches(&self, package: &str) -> bool {
        pnpr_package_pattern::matches(self.shape(), package)
    }

    /// Whether this pattern matches every package the `other` pattern matches
    /// (i.e. `self` ⊇ `other`). Decides source shadowing in [`crate::Registries::validate`].
    ///
    /// A union of earlier patterns can only shadow `other` through a single
    /// member: the one unbounded case (many `@<scope>/*` covering `@*/*`)
    /// would need every scope enumerated, which is impossible, so per-pattern
    /// coverage is sufficient for union coverage in this language.
    #[must_use]
    pub fn covers(&self, other: &PackagePattern) -> bool {
        pnpr_package_pattern::covers(self.shape(), other.shape())
    }

    fn shape(&self) -> Shape<'_> {
        match self {
            PackagePattern::All => Shape::All,
            PackagePattern::AnyScoped => Shape::AnyScoped,
            PackagePattern::Scope(scope) => Shape::Scope(scope),
            PackagePattern::Namespace(namespace) => Shape::Namespace(namespace),
            PackagePattern::Exact(name) => Shape::Exact(name),
        }
    }
}

impl fmt::Display for PackagePattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PackagePattern::All => f.write_str("**"),
            PackagePattern::AnyScoped => f.write_str("@*/*"),
            PackagePattern::Scope(scope) => write!(f, "@{}/*", scope.as_str()),
            PackagePattern::Namespace(namespace) => write!(f, "{}/*", namespace.as_str()),
            PackagePattern::Exact(name) => f.write_str(name),
        }
    }
}

/// The wildcard shapes an ecosystem's names can carry, for the message an
/// operator reads when theirs is not one of them.
pub(super) fn wildcard_shapes(ecosystem: Ecosystem) -> &'static str {
    match ecosystem {
        Ecosystem::Npm => "`@scope/*` or `@*/*`",
        Ecosystem::Oci => "`<namespace>/*`",
        Ecosystem::Maven => "`<groupId>/*`",
        Ecosystem::Cargo | Ecosystem::Pypi | Ecosystem::Files => "nothing narrower",
    }
}

pub(super) fn invalid_pattern(pattern: String, ecosystem: Ecosystem) -> RegistryConfigError {
    RegistryConfigError::InvalidPattern { pattern, ecosystem }
}

/// Reject a router source whose claims an earlier source already covers.
///
/// A source is unreachable when every name it claims is already claimed by an
/// earlier source, the misordered-catch-all hazard and its general form.
/// Rejecting it makes a shadowed private source a startup error, not a silent
/// public fall-through.
///
/// The whole-source check only fires when *all* of a source's patterns are
/// covered, so the partial case is caught per pattern: one dead claim of an
/// otherwise-reachable source would otherwise silently send a private package
/// to the origin an earlier catch-all or scope claim points at. An identical
/// claim by two sources is the same defect: whichever is listed later never
/// receives the name, which is genuinely ambiguous provenance the operator must
/// resolve in the declared namespaces, not by order.
pub(super) fn reject_shadowed_source(
    router: &str,
    source: &str,
    index: usize,
    patterns: &[PackagePattern],
    seen: &[&PackagePattern],
) -> Result<(), RegistryConfigError> {
    if patterns
        .iter()
        .all(|pattern| {
            seen.iter()
                .any(|earlier| earlier.covers(pattern))
        })
    {
        return Err(RegistryConfigError::UnreachableSource {
            router: router.to_string(),
            index,
            source: source.to_string(),
        });
    }
    for pattern in patterns {
        if let Some(earlier) = seen
            .iter()
            .find(|&&earlier| earlier.covers(pattern))
        {
            return Err(RegistryConfigError::ShadowedPattern {
                router: router.to_string(),
                source: source.to_string(),
                pattern: pattern.to_string(),
                by: earlier.to_string(),
            });
        }
    }
    Ok(())
}

/// Reject a duplicate pattern within one concrete registry's declared namespace.
pub(super) fn validate_namespace(
    registry: &str,
    patterns: &[PackagePattern],
) -> Result<(), RegistryConfigError> {
    for (index, pattern) in patterns.iter().enumerate() {
        if patterns[..index].contains(pattern) {
            return Err(RegistryConfigError::DuplicatePattern {
                registry: registry.to_string(),
                pattern: pattern.to_string(),
            });
        }
    }
    Ok(())
}
