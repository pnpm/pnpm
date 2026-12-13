mod crate_tool;
mod purl;

use crate::{
    cli_args::add::AddRequest,
    engine_pm::selector::rust_toolchain_request,
};
use miette::Result;
use percent_encoding::percent_decode_str;
use purl::{
    Purl,
    PurlType,
};

const CARGO_PROTOCOL: &str = "crate:";
const PYTHON_PROTOCOL: &str = "pypi:";

/// A package request routed to a non-Node.js ecosystem.
///
/// New language protocols belong here. The npm add path only receives the
/// selectors left in [`PackageSpecifierPlan::node_packages`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EcosystemPackageSpecifier {
    Cargo(RegistryPackageSpecifier),
    Python(String),
    /// `rust[@<channel>]`: the project's Rust toolchain.
    RustToolchain(pnpm_rust_toolchain::Channel),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RegistryPackageSpecifier {
    pub(crate) name: String,
    pub(crate) version_spec: Option<String>,
}

/// `rustup[@<version>]` in a group of crates: the crates of the group run
/// with rustup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RustupRequest {
    version: Option<String>,
}

impl RustupRequest {
    /// The rustup version asked for. `None` asks for the newest stable one.
    pub(crate) fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }
}

/// The crates one `pnpm add -g` selector installs, which a comma separates,
/// and the rustup they run with when the selector names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CrateGroup {
    pub(crate) crates: Vec<RegistryPackageSpecifier>,
    pub(crate) rustup: Option<RustupRequest>,
}

/// The name that stands for rustup in a group of crates.
const RUSTUP: &str = "rustup";

/// Take the selectors that name a crate out of `requests`, each as the
/// group its commas make.
pub(crate) fn take_crate_groups(
    requests: Vec<AddRequest>,
) -> Result<(Vec<CrateGroup>, Vec<AddRequest>)> {
    let mut groups = Vec::new();
    let mut others = Vec::new();
    for request in requests {
        match crate_group(request.selector()) {
            Some(group) => groups.push(group?),
            None => others.push(request),
        }
    }
    Ok((groups, others))
}

/// The group `selector` names. `None` when no part of it names a crate.
///
/// A comma also joins the comparators of a Cargo version requirement, so a
/// part that names neither a crate nor rustup continues the crate before it.
fn crate_group(selector: &str) -> Option<Result<CrateGroup>> {
    let mut members = Vec::<String>::new();
    for part in selector.split(',') {
        match members.last_mut() {
            Some(member) if is_crate(member) && !is_crate(part) && !is_rustup(part) => {
                member.push(',');
                member.push_str(part);
            }
            _ => members.push(part.to_string()),
        }
    }
    members
        .iter()
        .any(|member| is_crate(member))
        .then(|| group_of(&members, selector))
}

fn group_of(members: &[String], selector: &str) -> Result<CrateGroup> {
    let mut group = CrateGroup { crates: Vec::new(), rustup: None };
    for member in members {
        match parse_crate_specifier(member) {
            Some(specifier) => group.crates.push(specifier?),
            None => group.rustup = Some(rustup_request(member, selector)?),
        }
    }
    Ok(group)
}

fn is_crate(member: &str) -> bool {
    parse_crate_specifier(member).is_some()
}

fn is_rustup(member: &str) -> bool {
    member
        .strip_prefix(RUSTUP)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('@'))
}

/// What a member of a crate group that is not a crate asks for, which can
/// only be rustup.
fn rustup_request(member: &str, selector: &str) -> Result<RustupRequest> {
    let version = match member.strip_prefix(RUSTUP) {
        Some("") => None,
        Some(rest) => match rest.strip_prefix('@') {
            Some(version) if !version.is_empty() => Some(version.to_string()),
            _ => return Err(not_in_a_crate_group(selector)),
        },
        None => return Err(not_in_a_crate_group(selector)),
    };
    Ok(RustupRequest { version })
}

fn not_in_a_crate_group(selector: &str) -> miette::Report {
    let selector = Shown(selector);
    miette::miette!("{selector} groups a crate with something that is neither a crate nor rustup")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PackageSpecifierPlan {
    pub(crate) node_packages: Vec<AddRequest>,
    pub(crate) ecosystem_packages: Vec<EcosystemPackageSpecifier>,
}

impl PackageSpecifierPlan {
    pub(crate) fn parse(package_names: impl IntoIterator<Item = AddRequest>) -> Result<Self> {
        let mut node_packages = Vec::new();
        let mut ecosystem_packages = Vec::new();
        for package_name in package_names {
            match parse_specifier(package_name)? {
                ParsedSpecifier::Node(package) => node_packages.push(package),
                ParsedSpecifier::Ecosystem(package) => ecosystem_packages.push(package),
            }
        }
        Ok(Self { node_packages, ecosystem_packages })
    }

    /// Move the `rust[@<channel>]` requests out of the npm packages: in a
    /// project they pin its Rust toolchain. A Package URL never names it.
    pub(crate) fn take_rust_toolchains(&mut self) -> Result<()> {
        let mut node_packages = Vec::with_capacity(self.node_packages.len());
        for request in std::mem::take(&mut self.node_packages) {
            let channel = request
                .may_name_a_tool()
                .then(|| rust_toolchain_request(request.selector()))
                .flatten();
            match channel {
                Some(channel) => {
                    let toolchain = EcosystemPackageSpecifier::RustToolchain(channel?);
                    self.ecosystem_packages.push(toolchain);
                }
                None => node_packages.push(request),
            }
        }
        self.node_packages = node_packages;
        Ok(())
    }

    pub(crate) fn has_rust_toolchain(&self) -> bool {
        self.ecosystem_packages
            .iter()
            .any(|specifier| matches!(specifier, EcosystemPackageSpecifier::RustToolchain(_)))
    }

    pub(crate) fn has_cargo(&self) -> bool {
        self.ecosystem_packages
            .iter()
            .any(|specifier| matches!(specifier, EcosystemPackageSpecifier::Cargo(_)))
    }

    pub(crate) fn has_python(&self) -> bool {
        self.ecosystem_packages
            .iter()
            .any(|specifier| matches!(specifier, EcosystemPackageSpecifier::Python(_)))
    }
}

/// A selector as a diagnostic prints it.
///
/// The text comes from the command line, and a purl can carry credentials in
/// a `repository_url` qualifier and control characters anywhere. Parsing
/// reads the raw specifier; only this form reaches a message, and it
/// redacts on the way out so a rejected selector cannot leak a password or
/// drive the terminal.
#[derive(Clone, Copy)]
pub(crate) struct Shown<'a>(pub(crate) &'a str);

impl Shown<'_> {
    /// The selector up to its first qualifier or subpath separator.
    ///
    /// `redact_and_sanitize` recognizes an authority only when the selector
    /// spells `://user:pass@` literally, and a purl percent-encodes those
    /// separators, so a `repository_url` qualifier can carry a password past
    /// it. Both components are rejected whole, so naming the package the
    /// selector asked for says everything the message needs.
    pub(super) fn without_qualifiers(self) -> Self {
        match self.0.find(['?', '#']) {
            Some(separator) => Self(&self.0[..separator]),
            None => self,
        }
    }
}

impl std::fmt::Display for Shown<'_> {
    /// `redact_and_sanitize` reads an authority only where the text spells
    /// `://user:pass@` literally, and every component of a purl may be
    /// percent-encoded, so the decision is made on the decoded text: a
    /// selector that encodes a separator hides its credentials from a check
    /// made on the raw text alone. What decoding leaves unreadable is
    /// stopped at instead. A selector with nothing to hide is quoted as it
    /// was written, which is what tells a reader that a component was
    /// encoded.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let decoded = percent_decode_str(self.0).decode_utf8_lossy();
        let redacted = pnpm_network::redact_and_sanitize(&decoded);
        if let Some(before) = before_embedded_userinfo(&redacted) {
            return formatter.write_str(before);
        }
        if redacted != decoded.as_ref() {
            return formatter.write_str(&redacted);
        }
        formatter.write_str(&pnpm_network::redact_and_sanitize(self.0))
    }
}

/// `text` up to the colon of a `user:pass@` that `redact_and_sanitize`
/// could not read, or [`None`] when it holds no such colon.
///
/// That helper recognizes an authority only where the text spells `://`
/// literally, and a selector can put anything between the colon and the
/// slashes: a decoded space, a byte that is not valid UTF-8, a malformed
/// `%ZZ`, a doubly encoded slash. No list of those is ever complete, so
/// what is looked for here is what credentials cannot do without, a colon
/// followed by an at-sign. Nothing pnpm installs pairs the two past its
/// protocol, so the message stops at the colon rather than quote what a
/// command line may have interpolated after it.
fn before_embedded_userinfo(text: &str) -> Option<&str> {
    let (protocol, rest) = past_protocol(text);
    let colon = rest.find(':')?;
    rest[colon..]
        .contains('@')
        .then(|| &text[..protocol.len() + colon])
}

/// `text` split into the protocol that introduces it and the rest, which is
/// where a colon can only come from what the selector carried. A purl type
/// reaches a message on its own and carries no protocol.
fn past_protocol(text: &str) -> (&str, &str) {
    for protocol in [CARGO_PROTOCOL, PYTHON_PROTOCOL] {
        if let Some(rest) = text.strip_prefix(protocol) {
            return (protocol, rest);
        }
    }
    match text.split_once(':') {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case(purl::SCHEME) => {
            (&text[..=scheme.len()], rest)
        }
        _ => ("", text),
    }
}

/// One `pnpm add` selector once its protocol has been resolved.
enum ParsedSpecifier {
    Node(AddRequest),
    Ecosystem(EcosystemPackageSpecifier),
}

fn parse_specifier(request: AddRequest) -> Result<ParsedSpecifier> {
    let specifier = request.selector();
    let source = Shown(specifier);
    if let Some(rest) = specifier.strip_prefix(CARGO_PROTOCOL) {
        return parse_registry_specifier(rest, source).map(cargo_specifier);
    }
    if let Some(rest) = specifier.strip_prefix(PYTHON_PROTOCOL) {
        return parse_python_specifier(rest, source).map(python_specifier);
    }
    let Some(body) = purl::strip_scheme(specifier) else {
        return Ok(ParsedSpecifier::Node(request));
    };
    parse_purl(&Purl::parse(body, source)?, source)
}

/// Routes a Package URL to the ecosystem its type names, spelling it the way
/// that ecosystem's own protocol would.
///
/// Every ecosystem here builds its selector by joining the purl's decoded
/// components, and each spelling has a grammar of its own: `name@spec` is an
/// npm alias, and a PEP 508 requirement carries extras and markers. Each
/// component is therefore validated before it is joined, so a decoded
/// separator cannot rewrite the selector into one for another package.
///
/// A purl version names one release rather than a range, so each arm rejects
/// a version its ecosystem would read as a range and pins the one it names.
fn parse_purl(purl: &Purl, source: Shown<'_>) -> Result<ParsedSpecifier> {
    match purl.package_type {
        PurlType::Npm => purl_node_specifier(purl, source)
            .map(AddRequest::from_package_url)
            .map(ParsedSpecifier::Node),
        PurlType::Cargo => purl_registry_specifier(purl, source).map(cargo_specifier),
        PurlType::Pypi => purl_python_specifier(purl, source).map(python_specifier),
    }
}

fn purl_node_specifier(purl: &Purl, source: Shown<'_>) -> Result<String> {
    let name = npm_name(purl, source)?;
    let Some(version) = purl.version.as_deref() else {
        return Ok(name);
    };
    if node_semver::Version::parse(version).is_err() {
        return Err(miette::miette!("{source} does not carry a valid npm version"));
    }
    Ok(format!("{name}@{version}"))
}

fn npm_name(purl: &Purl, source: Shown<'_>) -> Result<String> {
    let name = match &purl.namespace {
        Some(namespace) => format!("{}/{}", npm_scope(namespace, source)?, purl.name),
        None => purl.name.clone(),
    };
    if pnpm_package_name::is_valid_old_npm_package_name(&name) {
        return Ok(name);
    }
    Err(miette::miette!("{source} does not name a valid npm package"))
}

/// An npm scope carries a leading `@`. A Package URL percent-encodes it into
/// the namespace, so `pkg:npm/%40babel/core` is the canonical spelling of
/// `@babel/core`, but producers often drop it and both are accepted here.
fn npm_scope(namespace: &str, source: Shown<'_>) -> Result<String> {
    if namespace.contains('/') {
        return Err(miette::miette!(
            "{source} has a multi-segment purl namespace, but an npm scope is a single segment"
        ));
    }
    if namespace.starts_with('@') {
        return Ok(namespace.to_string());
    }
    Ok(format!("@{namespace}"))
}

/// Cargo reads a bare version as a caret range, so the pin needs a leading
/// `=` that the `crate:` spelling does not.
fn purl_registry_specifier(purl: &Purl, source: Shown<'_>) -> Result<RegistryPackageSpecifier> {
    reject_namespace(purl, source)?;
    reject_invalid_cargo_name(&purl.name, source)?;
    let Some(version) = &purl.version else {
        return parse_registry_specifier(&purl.name, source);
    };
    if semver::Version::parse(version).is_err() {
        return Err(miette::miette!("{source} does not carry a valid Cargo version"));
    }
    parse_registry_specifier(&format!("{}@={version}", purl.name), source)
}

fn purl_python_specifier(purl: &Purl, source: Shown<'_>) -> Result<String> {
    reject_namespace(purl, source)?;
    let name = pypi_project_name(purl, source)?;
    let Some(version) = &purl.version else {
        return python_requirement(name, source);
    };
    if version.parse::<pep440_rs::Version>().is_err() {
        return Err(miette::miette!("{source} does not carry a valid PyPI version"));
    }
    python_requirement(&format!("{name}=={version}"), source)
}

/// A project name as PEP 508 spells it: ASCII alphanumerics joined by
/// `.`, `-`, or `_`, starting and ending with an alphanumeric.
fn pypi_project_name<'a>(purl: &'a Purl, source: Shown<'_>) -> Result<&'a str> {
    let name = purl.name.as_str();
    if name.starts_with(|ch: char| ch.is_ascii_alphanumeric())
        && name.ends_with(|ch: char| ch.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Ok(name);
    }
    Err(miette::miette!("{source} does not name a valid PyPI project"))
}

fn reject_namespace(purl: &Purl, source: Shown<'_>) -> Result<()> {
    if purl.namespace.is_some() {
        let package_type = &purl.package_type;
        return Err(miette::miette!(
            "{source} has a purl namespace, which type `{package_type}` does not define"
        ));
    }
    Ok(())
}

fn cargo_specifier(package: RegistryPackageSpecifier) -> ParsedSpecifier {
    ParsedSpecifier::Ecosystem(EcosystemPackageSpecifier::Cargo(package))
}

fn python_specifier(requirement: String) -> ParsedSpecifier {
    ParsedSpecifier::Ecosystem(EcosystemPackageSpecifier::Python(requirement))
}

/// A `pypi:` specifier as a PEP 508 requirement. Direct URL references
/// (`name @ <url>`, `name[extra] @ <url> ; marker`) stay PEP 508 URL
/// requirements; `name@version` becomes an exact pin unless the version
/// already carries its own comparison operator.
fn parse_python_specifier(specifier: &str, source: Shown<'_>) -> Result<String> {
    let marker_start = specifier.find(';');
    let at_pos = specifier.find('@');
    let Some(at) = at_pos.filter(|&at| marker_start.is_none_or(|semi| at < semi)) else {
        return python_requirement(specifier, source);
    };
    let (head, rest) = (&specifier[..at], &specifier[at + 1..]);
    let trimmed = rest.trim_start();
    if trimmed.is_empty() || trimmed.starts_with(';') {
        return Err(miette::miette!("missing version after `@` in {source}"));
    }
    if starts_with_url_scheme(trimmed) {
        return python_requirement(specifier, source);
    }
    let operator = if trimmed.starts_with(['<', '>', '=', '!', '~']) { "" } else { "==" };
    python_requirement(&format!("{}{operator}{trimmed}", head.trim_end()), source)
}

fn starts_with_url_scheme(text: &str) -> bool {
    let Some((scheme, _)) = text.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    chars.next().is_some_and(|first| first.is_ascii_alphabetic())
        && chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'))
}

fn python_requirement(requirement: &str, source: Shown<'_>) -> Result<String> {
    pnpm_python_resolver::parse_requirement(requirement)
        .and_then(|parsed| {
            if let Some(pnpm_python_installer::VersionOrUrl::Url(url)) = &parsed.version_or_url {
                pnpm_python_resolver::Source::parse(url.as_str())?;
            }
            Ok(parsed.to_string())
        })
        .map_err(|error| {
            let decoded = percent_decode_str(source.0).decode_utf8_lossy();
            let redacted = pnpm_network::redact_and_sanitize(&decoded);
            if before_embedded_userinfo(&redacted).is_some() {
                return miette::miette!("invalid Python requirement in {source}");
            }
            let sanitized = pnpm_network::redact_and_sanitize(&error.to_string());
            miette::miette!("{sanitized}")
        })
}

/// A crates.io package name: ASCII alphanumerics joined by `-` or `_`.
///
/// A purl carries the name as its own component, so it is checked before
/// the `@` is appended: a decoded `@` would otherwise read back as the
/// version separator and name a different crate.
fn reject_invalid_cargo_name(name: &str, source: Shown<'_>) -> Result<()> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(miette::miette!("invalid Cargo package name in {source}"));
    }
    Ok(())
}

/// The crate a `crate:` specifier or a `pkg:cargo/` Package URL names.
/// `None` for any other specifier.
pub(crate) fn parse_crate_specifier(specifier: &str) -> Option<Result<RegistryPackageSpecifier>> {
    let source = Shown(specifier);
    if let Some(rest) = specifier.strip_prefix(CARGO_PROTOCOL) {
        return Some(parse_registry_specifier(rest, source));
    }
    match Purl::parse(purl::strip_scheme(specifier)?, source) {
        Ok(purl) if matches!(purl.package_type, PurlType::Cargo) => {
            Some(purl_registry_specifier(&purl, source))
        }
        Ok(_) => None,
        Err(error) => Some(Err(error)),
    }
}

fn parse_registry_specifier(
    specifier: &str,
    source: Shown<'_>,
) -> Result<RegistryPackageSpecifier> {
    let (name, version_spec) = specifier
        .rsplit_once('@')
        .map(|(name, version)| (name, Some(version)))
        .unwrap_or((specifier, None));
    reject_invalid_cargo_name(name, source)?;
    if version_spec == Some("") {
        return Err(miette::miette!("missing version after `@` in {source}"));
    }
    if let Some(version) = version_spec {
        if version.contains(':') {
            return Err(miette::miette!(
                "{source} is not supported by the crates.io-only proof of concept"
            ));
        }
        semver::VersionReq::parse(version)
            .map_err(|_| miette::miette!("invalid Cargo version requirement in {source}"))?;
    }
    Ok(RegistryPackageSpecifier {
        name: name.to_string(),
        version_spec: version_spec.map(str::to_string),
    })
}

#[cfg(test)]
mod tests;
