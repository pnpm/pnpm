use derive_more::{
    Display,
    Error,
};
use node_semver::{
    SemverError,
    Version,
};
use serde::{
    Deserialize,
    Serialize,
};
use std::{
    borrow::Cow,
    cell::Cell,
    fmt,
    str::FromStr,
};

/// Version slot of a [`PkgVerPeer`]: a semver, the raw path of an
/// injected workspace `file:<path>` dep, or an opaque non-semver
/// reference (typically a tarball or git URL).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum VersionPart {
    Semver(Version),
    /// Path portion of a `file:<path>` dep, scheme stripped.
    File(String),
    /// `<registryName>:<version>`: a package resolved from a named
    /// registry, keyed registry-qualified so the same name@version from
    /// different registries stays distinct (lockfile format 12.0).
    RegistryQualified {
        registry_name: String,
        version: Version,
    },
    /// Non-semver reference preserved verbatim. The raw reference
    /// (e.g. a `https://codeload.github.com/...` tarball URL, a
    /// `git+...` URL, or a custom resolution id) is written into the
    /// version slot of importer entries and `packages:` / `snapshots:`
    /// keys when no semver applies. Pacquet preserves the string so the
    /// lockfile round-trips byte-for-byte and downstream resolvers
    /// can inspect it.
    NonSemver(String),
}

impl VersionPart {
    /// Whether this names a version of a registry package: a semver
    /// version, from the default registry or a named one.
    #[must_use]
    pub fn is_registry(&self) -> bool {
        match self {
            VersionPart::Semver(_) | VersionPart::RegistryQualified { .. } => true,
            VersionPart::File(_) | VersionPart::NonSemver(_) => false,
        }
    }
}

impl fmt::Display for VersionPart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VersionPart::Semver(version) => version.fmt(f),
            VersionPart::File(path) => write!(f, "file:{path}"),
            VersionPart::RegistryQualified { registry_name, version } => {
                write!(f, "{registry_name}:{version}")
            }
            VersionPart::NonSemver(raw) => f.write_str(raw),
        }
    }
}

/// Suffix type of [`PkgNameVerPeer`](crate::PkgNameVerPeer) and
/// type of [`ResolvedDependencySpec::version`](crate::ResolvedDependencySpec::version).
///
/// Example: `1.21.3(@types/react@17.0.49)(react-dom@17.0.2)(react@17.0.2)`
///
/// Runtime entries (pnpm v11's `node@runtime:` /  `deno@runtime:` /
/// `bun@runtime:` deps) carry a `runtime:` prefix in front of the
/// version part (e.g. `runtime:22.0.0`). The next lockfile format
/// writes it as `tool:`.
///
/// **NOTE:** The peer part isn't guaranteed to be correct. It is only assumed to be.
#[derive(Debug, Display, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[display("{prefix}{version}{peer}")]
#[serde(try_from = "Cow<'de, str>", into = "String")]
pub struct PkgVerPeer {
    /// Scheme prefix (e.g. `runtime:`) preserved verbatim through
    /// the round-trip.
    prefix: Prefix,
    version: VersionPart,
    peer: String,
}

/// Optional scheme prefix on a [`PkgVerPeer`].
///
/// Pnpm v11 introduces `runtime:` for runtime dependencies; pacquet
/// preserves the substring so the resulting depPath
/// (e.g. `node@runtime:22.0.0`) round-trips correctly and downstream
/// consumers can discriminate runtime entries by their prefix instead of
/// substring-searching the depPath.
///
/// The enum is closed because pnpm only defines this one scheme so
/// far; if upstream adds another (e.g. `tag:`), add a variant here
/// rather than turning the prefix into an unbounded string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Prefix {
    /// No prefix, plain semver.
    None,
    /// `runtime:`: runtime dependency specifier (`node@runtime:`,
    /// `deno@runtime:`, `bun@runtime:`). Also read from `tool:`, the
    /// spelling the next lockfile format writes.
    Runtime,
    /// `aqua:`: a tool of the aqua registry (`jq@aqua:jqlang/jq@1.8.2`).
    Aqua,
    /// `gh-release:`: a tool installed from a repository's GitHub release
    /// assets (`cargo-insta@gh-release:mitsuhiko/insta@1.49.0`).
    GhRelease,
    /// `crate:`: a tool built from the sources of a crate
    /// (`cargo-nextest@crate:0.9.100`).
    Crate,
    /// `pypi:`: a tool installed from the wheels of a Python distribution
    /// (`pre-commit@pypi:4.0.1`).
    Pypi,
}

impl Prefix {
    /// String form, including the trailing `:` for non-`None`
    /// variants. Round-trips through the parser.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Prefix::None => "",
            Prefix::Runtime => "runtime:",
            Prefix::Aqua => "aqua:",
            Prefix::GhRelease => "gh-release:",
            Prefix::Crate => "crate:",
            Prefix::Pypi => "pypi:",
        }
    }

    /// Whether the package is a tool pnpm provisions and not an npm
    /// package.
    #[must_use]
    pub const fn is_tool(self) -> bool {
        matches!(
            self,
            Prefix::Runtime | Prefix::Aqua | Prefix::GhRelease | Prefix::Crate | Prefix::Pypi,
        )
    }

    /// Whether the package is a tool that only a project's
    /// `devDependencies` may list: an `aqua:`, `gh-release:`, `crate:`, or
    /// `pypi:` tool.
    #[must_use]
    pub const fn is_project_tool(self) -> bool {
        matches!(self, Prefix::Aqua | Prefix::GhRelease | Prefix::Crate | Prefix::Pypi)
    }

    /// Whether the version after the prefix is kept as its ecosystem
    /// spells it, which node-semver does not always round-trip, so it is
    /// no npm version.
    const fn keeps_version_verbatim(self) -> bool {
        matches!(self, Prefix::Crate | Prefix::Pypi)
    }
}

impl fmt::Display for Prefix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Prefix::Runtime => f.write_str(RuntimeSpelling::current().as_str()),
            _ => f.write_str(self.as_str()),
        }
    }
}

/// How [`Prefix::Runtime`] is written on the current thread. The next
/// lockfile format spells it `tool:`, the v9 format `runtime:`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RuntimeSpelling {
    Runtime,
    Tool,
}

thread_local! {
    static RUNTIME_SPELLING: Cell<RuntimeSpelling> = const { Cell::new(RuntimeSpelling::Runtime) };
}

impl RuntimeSpelling {
    pub(crate) fn current() -> Self {
        RUNTIME_SPELLING.get()
    }

    const fn as_str(self) -> &'static str {
        match self {
            RuntimeSpelling::Runtime => Prefix::Runtime.as_str(),
            RuntimeSpelling::Tool => pnpm_tool_protocol::TOOL_PROTOCOL,
        }
    }

    /// Runs `write` with this spelling on the current thread, then restores
    /// the previous one, also when `write` panics. Work `write` hands to
    /// other threads has to set the spelling there too.
    pub(crate) fn scope<Output>(self, write: impl FnOnce() -> Output) -> Output {
        struct Restore(RuntimeSpelling);
        impl Drop for Restore {
            fn drop(&mut self) {
                RUNTIME_SPELLING.set(self.0);
            }
        }
        let _restore = Restore(RUNTIME_SPELLING.replace(self));
        write()
    }
}

impl PkgVerPeer {
    /// Get the version part. The `runtime:` prefix (if any) is
    /// stripped, callers that need to discriminate runtime
    /// entries should consult [`PkgVerPeer::prefix`] instead.
    #[must_use]
    pub fn version(&self) -> &'_ VersionPart {
        &self.version
    }

    /// The name and the version of an `aqua:` or `gh-release:` tool. A
    /// tool's version part names the tool before its version:
    /// `aqua:jqlang/jq@1.8.2`.
    #[must_use]
    pub fn registry_tool(&self) -> Option<(&'_ str, &'_ str)> {
        let VersionPart::NonSemver(text) = &self.version else {
            return None;
        };
        let (name, version) = text.rsplit_once('@')?;
        matches!(self.prefix, Prefix::Aqua | Prefix::GhRelease).then_some((name, version))
    }

    /// The version of a `crate:` tool: `crate:0.9.100`. The key's name is
    /// the crate's.
    #[must_use]
    pub fn crate_version(&self) -> Option<&'_ str> {
        self.verbatim_version(Prefix::Crate)
    }

    /// The version of a `pypi:` tool: `pypi:4.0.1`. The key's name is the
    /// normalized name of the distribution.
    #[must_use]
    pub fn pypi_version(&self) -> Option<&'_ str> {
        self.verbatim_version(Prefix::Pypi)
    }

    /// The version of a `crate:` or `pypi:` tool, whose key names the tool.
    #[must_use]
    pub fn named_tool_version(&self) -> Option<&'_ str> {
        self.crate_version().or_else(|| self.pypi_version())
    }

    fn verbatim_version(&self, prefix: Prefix) -> Option<&'_ str> {
        let VersionPart::NonSemver(version) = &self.version else {
            return None;
        };
        (self.prefix == prefix).then_some(version.as_str())
    }

    /// Semver `Version` if this is a [`VersionPart::Semver`], else
    /// `None`. Use from call sites that need `major` / `minor` /
    /// `patch`. Display via [`PkgVerPeer::version`] covers the rest.
    #[must_use]
    pub fn version_semver(&self) -> Option<&'_ Version> {
        match &self.version {
            VersionPart::Semver(version) => Some(version),
            // Registry-qualified versions are excluded deliberately: their
            // semver only pins a version *within* their named registry, so
            // generic reuse/preference paths that key on bare semver must
            // treat them as opaque. Callers that route by registry consult
            // [`PkgVerPeer::registry_qualified`] instead.
            VersionPart::File(_)
            | VersionPart::NonSemver(_)
            | VersionPart::RegistryQualified { .. } => None,
        }
    }

    /// The semver of a registry package, whether or not its key names the
    /// registry. For a caller that has already settled which registry the
    /// key belongs to.
    #[must_use]
    pub fn registry_version(&self) -> Option<&'_ Version> {
        match &self.version {
            VersionPart::Semver(version) | VersionPart::RegistryQualified { version, .. } => {
                Some(version)
            }
            VersionPart::File(_) | VersionPart::NonSemver(_) => None,
        }
    }

    /// The `(registry_name, version)` pair of a registry-qualified version
    /// slot (`<registryName>:<version>`), if this is one.
    #[must_use]
    pub fn registry_qualified(&self) -> Option<(&'_ str, &'_ Version)> {
        match &self.version {
            VersionPart::RegistryQualified { registry_name, version } => {
                Some((registry_name, version))
            }
            _ => None,
        }
    }

    /// Get the peer part.
    #[must_use]
    pub fn peer(&self) -> &'_ str {
        self.peer.as_str()
    }

    /// Get the prefix variant.
    #[must_use]
    pub fn prefix(&self) -> Prefix {
        self.prefix
    }

    /// Destructure the struct into a tuple of version and peer.
    /// The prefix (if any) is dropped. Callers
    /// that need the prefix should access it via
    /// [`PkgVerPeer::prefix`] before destructuring.
    #[must_use]
    pub fn into_tuple(self) -> (VersionPart, String) {
        let PkgVerPeer { prefix: _, version, peer } = self;
        (version, peer)
    }

    /// Return a copy with the peer-dependency suffix cleared.
    ///
    /// The result preserves the original `prefix` and `version` slots
    /// byte-for-byte, so no parse-and-render round-trip runs. Callers
    /// that need the metadata-map key for a peer-variant snapshot key
    /// should reach for this instead of stringifying and re-parsing,
    /// some legitimately-resolved snapshot keys carry a `version` slot
    /// (e.g. a workspace `link:<rel-path>(peer@x)` shape under
    /// `linkWorkspacePackages: true`) whose `Display` form would not
    /// re-parse as a [`PkgVerPeer`].
    #[must_use]
    pub fn without_peer(&self) -> PkgVerPeer {
        PkgVerPeer { prefix: self.prefix, version: self.version.clone(), peer: String::new() }
    }

    /// The `(patch_hash=…)` group the peer part begins with, or `""`. The
    /// writer puts the patch group before every peer group.
    #[must_use]
    pub fn patch_group(&self) -> &'_ str {
        if !self.peer.starts_with("(patch_hash=") {
            return "";
        }
        self.peer
            .find(')')
            .map_or("", |close| &self.peer[..=close])
    }

    /// This value with the peer groups dropped and the patch group kept.
    #[must_use]
    pub fn without_peer_bindings(&self) -> PkgVerPeer {
        self.with_peer(self.patch_group().to_string())
    }

    /// This value with its peer part, patch group included, replaced by `peer`.
    #[must_use]
    pub fn with_peer(&self, peer: String) -> PkgVerPeer {
        PkgVerPeer { prefix: self.prefix, version: self.version.clone(), peer }
    }
}

/// Error when parsing [`PkgVerPeer`] from a string.
#[derive(Debug, Display, Error)]
pub enum ParsePkgVerPeerError {
    #[display("Failed to parse the version part: {_0}")]
    ParseVersionFailure(#[error(source)] SemverError),
    #[display("Mismatch parenthesis")]
    MismatchParenthesis,
    #[display("Empty path after `file:` scheme")]
    EmptyFilePath,
    #[display("`runtime:` and `file:` schemes are mutually exclusive")]
    ConflictingSchemes,
}

fn parse_prefixed_version_part(
    prefix: Prefix,
    input: &str,
) -> Result<VersionPart, ParsePkgVerPeerError> {
    if prefix.keeps_version_verbatim() && !input.is_empty() {
        return Ok(VersionPart::NonSemver(input.to_string()));
    }
    parse_version_part(input)
}

fn parse_version_part(input: &str) -> Result<VersionPart, ParsePkgVerPeerError> {
    if let Some(path) = input.strip_prefix("file:") {
        if path.is_empty() {
            return Err(ParsePkgVerPeerError::EmptyFilePath);
        }
        return Ok(VersionPart::File(path.to_string()));
    }
    // Upstream's `parse` in `deps/path/src/index.ts` (pnpm@1819226b51)
    // falls back to `nonSemverVersion` whenever `semver.valid` rejects
    // the version, so tarball / git URLs and other custom resolution
    // ids in the version slot still parse. Mirror that here, only an
    // empty body is a hard error.
    if let Some((registry_name, version)) = pnpm_deps_path::parse_registry_qualified_version(input)
    {
        return Ok(VersionPart::RegistryQualified {
            registry_name: registry_name.to_string(),
            version,
        });
    }
    match input.parse::<Version>() {
        Ok(version) => Ok(VersionPart::Semver(version)),
        Err(err) if input.is_empty() => Err(ParsePkgVerPeerError::ParseVersionFailure(err)),
        Err(_) => Ok(VersionPart::NonSemver(input.to_string())),
    }
}

impl FromStr for PkgVerPeer {
    type Err = ParsePkgVerPeerError;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        // Strip a leading `runtime:` (or future scheme) before
        // anything else. Pnpm v11 writes the depPath with the
        // scheme prefix flush against the semver, e.g.
        // `runtime:22.0.0`, splitting it off here keeps the
        // parenthesis-based peer-suffix detection below unchanged.
        let scheme = [
            (Prefix::Runtime, Prefix::Runtime.as_str()),
            (Prefix::Runtime, pnpm_tool_protocol::TOOL_PROTOCOL),
            (Prefix::Aqua, Prefix::Aqua.as_str()),
            (Prefix::GhRelease, Prefix::GhRelease.as_str()),
            (Prefix::Crate, Prefix::Crate.as_str()),
            (Prefix::Pypi, Prefix::Pypi.as_str()),
        ]
        .into_iter()
        .find_map(|(prefix, spelling)| Some((prefix, value.strip_prefix(spelling)?)));
        let (prefix, body) = scheme.unwrap_or((Prefix::None, value));

        // Pnpm never writes `runtime:file:...`; rejecting it here keeps
        // [`PkgVerPeer::to_string`] byte-stable (a silent acceptance would
        // round-trip back as `file:...` with the prefix dropped).
        if prefix.is_tool() && body.starts_with("file:") {
            return Err(ParsePkgVerPeerError::ConflictingSchemes);
        }

        if body.starts_with("file:") {
            let base = pnpm_deps_path::remove_suffix(body);
            let version = parse_version_part(base)?;
            return Ok(PkgVerPeer { prefix, version, peer: body[base.len()..].to_string() });
        }

        if !body.ends_with(')') {
            if body.find(['(', ')']).is_some() {
                return Err(ParsePkgVerPeerError::MismatchParenthesis);
            }

            let version = parse_prefixed_version_part(prefix, body)?;
            return Ok(PkgVerPeer { prefix, version, peer: String::new() });
        }

        let opening_parenthesis =
            body.find('(').ok_or(ParsePkgVerPeerError::MismatchParenthesis)?;
        let version = parse_prefixed_version_part(prefix, &body[..opening_parenthesis])?;
        let peer = body[opening_parenthesis..].to_string();
        Ok(PkgVerPeer { prefix, version, peer })
    }
}

impl<'a> TryFrom<Cow<'a, str>> for PkgVerPeer {
    type Error = ParsePkgVerPeerError;
    fn try_from(value: Cow<'a, str>) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl From<PkgVerPeer> for String {
    fn from(value: PkgVerPeer) -> Self {
        value.to_string()
    }
}

#[cfg(test)]
mod tests;
