//! Bare-specifier parsing for the local-filesystem resolver.
//!
//! Decides whether a wanted dep is a local-filesystem shape (and which
//! protocol, `link:` vs `file:`) and builds the [`LocalPackageSpec`]
//! the resolver consumes.

use std::path::{
    Path,
    PathBuf,
};

use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_fs::{
    lexical_normalize,
    relative_path,
};
use pnpm_local_spec::{
    is_filespec,
    is_tarball_filename,
    normalize_specifier,
};
use pnpm_resolving_resolver_base::PkgResolutionId;

#[cfg(not(target_family = "wasm"))]
use home::home_dir;
#[cfg(target_family = "wasm")]
use pnpm_fs::home_dir;

/// The wanted-dependency slice the local resolver consumes.
#[derive(Debug, Default, Clone)]
pub struct WantedLocalDependency {
    pub bare_specifier: String,
    /// `dependenciesMeta[*].injected` for this entry. When set on a
    /// directory dep the resolver picks `file:` (copy semantics)
    /// instead of `link:` (symlink semantics).
    pub injected: bool,
}

/// Parsed local-spec the resolver chain consumes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LocalPackageSpec {
    /// Where the directory will be addressed from inside the lockfile.
    /// For directories: a normalized path string (relative to the
    /// lockfile dir for injected file:, absolute for link:).
    pub dependency_path: String,
    /// Absolute path the resolver actually inspects (the location of
    /// `package.json` for directories, the tarball file for files).
    pub fetch_spec: PathBuf,
    /// Branded identifier the install layer uses to dedupe and key
    /// into the lockfile. Formatted as `<protocol><normalized-path>`.
    pub id: PkgResolutionId,
    pub kind: LocalSpecKind,
    /// Normalized echo of the bare specifier (with the chosen
    /// protocol prefix). The dispatcher writes this back to the
    /// manifest spec when `add` / `update` runs.
    pub normalized_bare_specifier: String,
    /// See [`crate::LocalResolveResult::resolved_via`].
    pub resolved_via: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LocalSpecKind {
    Directory,
    File,
}

/// Options shared by [`parse_local_scheme`] and [`parse_local_path`].
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct ParseOptions {
    pub preserve_absolute_paths: bool,
    /// `inject-workspace-packages` config. Injects a `workspace:` directory
    /// dependency the same way the name/range workspace match in
    /// `resolving-npm-resolver` does. Other specifiers ignore it.
    pub inject_workspace_packages: bool,
}

/// `path:` is rejected so users get a nudge toward `link:` / `file:`.
#[derive(Debug, Display, Error, Diagnostic, Clone)]
#[display(
    "Local dependencies via `path:` protocol are not supported. \
     Use the `link:` protocol for folder dependencies and `file:` for local tarballs"
)]
#[diagnostic(code(ERR_PNPM_PATH_IS_UNSUPPORTED_PROTOCOL))]
pub struct PathProtocolNotSupportedError {
    pub bare_specifier: String,
    pub protocol: String,
}

/// Parse a wanted dep with an explicit local-scheme prefix
/// (`link:` / `workspace:` / `file:`). Returns `Ok(None)` when the
/// specifier doesn't carry one of those prefixes; returns
/// `Err(PathProtocolNotSupportedError)` for `path:`.
pub(crate) fn parse_local_scheme(
    wd: &WantedLocalDependency,
    project_dir: &Path,
    lockfile_dir: &Path,
    opts: ParseOptions,
) -> Result<Option<LocalPackageSpec>, PathProtocolNotSupportedError> {
    let bare = wd.bare_specifier.as_str();
    if let Some(kind) = scheme_kind(bare) {
        return Ok(Some(from_local(wd, project_dir, lockfile_dir, kind, opts)));
    }
    if let Some(rest) = bare.strip_prefix("path:") {
        let _ = rest;
        return Err(PathProtocolNotSupportedError {
            bare_specifier: bare.to_string(),
            protocol: "path:".to_string(),
        });
    }
    Ok(None)
}

/// Parse a wanted dep by path shape alone, no scheme prefix. The
/// dispatcher calls this *after* [`parse_local_scheme`] so explicit
/// `link:`/`file:`/`workspace:`/`path:` prefixes don't slip through.
pub(crate) fn parse_local_path(
    wd: &WantedLocalDependency,
    project_dir: &Path,
    lockfile_dir: &Path,
    opts: ParseOptions,
) -> Option<LocalPackageSpec> {
    path_kind(&wd.bare_specifier).map(|kind| from_local(wd, project_dir, lockfile_dir, kind, opts))
}

/// What a specifier with a `link:`, `workspace:`, or `file:` protocol names.
fn scheme_kind(bare: &str) -> Option<LocalSpecKind> {
    if bare.starts_with("link:") || bare.starts_with("workspace:") {
        return Some(LocalSpecKind::Directory);
    }
    bare.starts_with("file:").then(|| file_or_directory(bare))
}

/// What a scheme-less specifier names, when its shape claims it. A specifier
/// with a protocol another resolver owns is never a path, even when that
/// resolver declines it, such as `npm:foo@file:../foo`.
fn path_kind(bare: &str) -> Option<LocalSpecKind> {
    (has_path_shape(bare) && !has_other_protocol(bare)).then(|| file_or_directory(bare))
}

/// Whether `bare` has a path shape but opens with a protocol another resolver
/// owns, so that resolver declined it and it is not a path either.
pub(crate) fn is_declined_protocol_path(bare: &str) -> bool {
    has_path_shape(bare) && has_other_protocol(bare)
}

fn has_path_shape(bare: &str) -> bool {
    is_tarball_filename(bare) || contains_path_sep(bare) || is_filespec(bare)
}

fn file_or_directory(bare: &str) -> LocalSpecKind {
    if is_tarball_filename(bare) { LocalSpecKind::File } else { LocalSpecKind::Directory }
}

/// The directory the local resolver links in place for `wanted`, resolved
/// against `project_dir`: a `link:` specifier, or a scheme-less directory
/// that `wanted` does not inject. `None` for a copy, a tarball, and every
/// shape the local resolver does not claim. A `workspace:` specifier is also
/// `None`, since `injectWorkspacePackages` decides whether it is a copy.
#[must_use]
pub fn linked_directory(wanted: &WantedLocalDependency, project_dir: &Path) -> Option<PathBuf> {
    let bare = wanted.bare_specifier.as_str();
    if bare.starts_with("workspace:") || bare.starts_with("path:") {
        return None;
    }
    let kind = scheme_kind(bare).or_else(|| path_kind(bare))?;
    (local_protocol(bare, kind, wanted.injected) == "link:").then(|| {
        local_spec_path(bare, project_dir)
    })
}

/// Whether `bare` starts, in any letter case, with a protocol that the npm,
/// JSR, catalog, git, or tarball resolver claims before the local one. Another `<word>:`
/// prefix, such as `ab:c/d`, stays a local path, as it does for the install.
fn has_other_protocol(bare: &str) -> bool {
    const CLAIMED: &[&str] = &[
        "npm",
        "jsr",
        "catalog",
        "github",
        "gitlab",
        "bitbucket",
        "gist",
        "git",
        "ssh",
        "http",
        "https",
    ];
    bare.split_once(':')
        .is_some_and(|(protocol, _)| {
            CLAIMED
                .iter()
                .any(|claimed| claimed.eq_ignore_ascii_case(protocol))
                || protocol
                    .get(..4)
                    .is_some_and(|head| head.eq_ignore_ascii_case("git+"))
        })
}

/// Build the final [`LocalPackageSpec`] from a wanted dep that has
/// already been claimed by either entry point.
fn from_local(
    wd: &WantedLocalDependency,
    project_dir: &Path,
    lockfile_dir: &Path,
    kind: LocalSpecKind,
    opts: ParseOptions,
) -> LocalPackageSpec {
    let bare = wd.bare_specifier.as_str();
    let spec = normalize_specifier(bare);

    let injected =
        wd.injected || (bare.starts_with("workspace:") && opts.inject_workspace_packages);
    let protocol = local_protocol(bare, kind, injected);
    let (fetch_spec, normalized_bare_specifier) =
        fetched_and_normalized(&spec, project_dir, protocol);

    let (dependency_path, id) = if protocol == "file:" {
        let path = normalize_relative_or_absolute(lockfile_dir, &fetch_spec, &spec, opts);
        let id = match kind {
            LocalSpecKind::Directory => PkgResolutionId::file_directory(&path),
            LocalSpecKind::File => PkgResolutionId::from(format!("file:{path}")),
        };
        (path, id)
    } else {
        let path = normalize_relative_or_absolute(project_dir, &fetch_spec, &spec, opts);
        (
            forward_slashes(fetch_spec.display().to_string()),
            PkgResolutionId::from(format!("link:{path}")),
        )
    };

    LocalPackageSpec {
        dependency_path,
        fetch_spec,
        id,
        kind,
        normalized_bare_specifier,
        resolved_via: resolved_via(bare),
    }
}

fn resolved_via(bare: &str) -> &'static str {
    if bare.starts_with("workspace:") { "workspace" } else { "local-filesystem" }
}

/// The protocol a local specifier resolves under. A `link:` directory is
/// referenced in place; everything else is copied, which is what `file:`
/// means here.
fn local_protocol(bare: &str, kind: LocalSpecKind, injected: bool) -> &'static str {
    if bare.starts_with("file:") {
        return "file:";
    }
    if bare.starts_with("link:") || (matches!(kind, LocalSpecKind::Directory) && !injected) {
        return "link:";
    }
    "file:"
}

/// The path a local specifier fetches from, and the specifier the manifest
/// records for it. A `~` or absolute specifier is recorded verbatim, unless
/// [`normalize_specifier`] would read that back as another path, as it reads
/// `link:/./x` as the project's `./x`. Such a specifier is recorded as the
/// path it resolves to when that form reads back correctly. A relative
/// specifier is recorded relative to the project.
fn fetched_and_normalized(spec: &str, project_dir: &Path, protocol: &str) -> (PathBuf, String) {
    let fetched = resolve_normalized_spec(spec, project_dir);
    if strip_tilde_prefix(spec).is_some() || is_absolute_specifier(spec) {
        let verbatim = format!("{protocol}{spec}");
        let resolved = format!("{protocol}{}", forward_slashes(fetched.display().to_string()));
        let recorded = if reads_back(&verbatim, spec, project_dir)
            || !reads_back(&resolved, spec, project_dir)
        {
            verbatim
        } else {
            resolved
        };
        return (fetched, recorded);
    }
    let relative = forward_slashes(relative_path(project_dir, &fetched).display().to_string());
    (fetched, format!("{protocol}{relative}"))
}

/// The specifier the manifest records for `wanted` when the local resolver
/// claims it by its path shape alone, such as `../lib`: the path relative to
/// `project_dir`, under the `link:` protocol for a directory or `file:` for a
/// tarball or an injected directory. `None` when the path shape does not
/// claim it.
///
/// `None` as well when no such specifier reads back as the path `wanted`
/// names, such as an absolute path whose first component opens with `.`.
#[must_use]
pub fn local_path_save_specifier(
    wanted: &WantedLocalDependency,
    project_dir: &Path,
) -> Option<String> {
    let spec = parse_local_path(wanted, project_dir, project_dir, ParseOptions::default())?;
    reads_back(&spec.normalized_bare_specifier, &wanted.bare_specifier, project_dir)
        .then_some(spec.normalized_bare_specifier)
}

/// Whether `recorded` and `spec` name the same path when the project in
/// `project_dir` declares them.
fn reads_back(recorded: &str, spec: &str, project_dir: &Path) -> bool {
    local_spec_path(recorded, project_dir) == local_spec_path(spec, project_dir)
}

/// The path a local specifier names when the project in `project_dir`
/// declares it: the directory or tarball the resolver reads. A `link:`,
/// `file:`, or `workspace:` protocol is optional. A rooted path without a
/// drive, such as `/vendor` on Windows, takes the drive of `project_dir`, so
/// the result compares equal to [`recorded_local_path`].
#[must_use]
pub fn local_spec_path(bare_specifier: &str, project_dir: &Path) -> PathBuf {
    let path = resolve_normalized_spec(&normalize_specifier(bare_specifier), project_dir);
    lexical_normalize(&project_dir.join(path))
}

/// The path a lockfile records for a local dependency, resolved against
/// `base_dir` by the host's path rules. Unlike [`local_spec_path`], it reads
/// no protocol or drive prefix: on Unix, `file:x` and `a:x` are directories
/// with those names.
#[must_use]
pub fn recorded_local_path(recorded: &str, base_dir: &Path) -> PathBuf {
    lexical_normalize(&base_dir.join(recorded))
}

/// [`local_spec_path`] of a specifier that [`normalize_specifier`] already
/// normalized.
fn resolve_normalized_spec(spec: &str, project_dir: &Path) -> PathBuf {
    match strip_tilde_prefix(spec) {
        Some(rest) => resolve_path(&home_dir().unwrap_or_default(), rest),
        None => resolve_path(project_dir, spec),
    }
}

/// Resolve `spec` against `where_dir`, mirroring Node's
/// [`path.resolve`](https://nodejs.org/api/path.html#pathresolvepaths):
/// a relative `spec` is joined onto `where_dir` first, and either way
/// the result's `.` and `..` components are collapsed lexically,
/// without touching the filesystem.
fn resolve_path(where_dir: &Path, spec: &str) -> PathBuf {
    if is_absolute_specifier(spec) {
        return lexical_normalize(Path::new(spec));
    }
    lexical_normalize(&where_dir.join(spec))
}

/// When `preserveAbsolutePaths` is on and the input spec is absolute,
/// the result keeps the absolute form (slash-normalised); otherwise
/// the result is relative to `relative_to`.
fn normalize_relative_or_absolute(
    relative_to: &Path,
    from_path: &Path,
    original_spec: &str,
    opts: ParseOptions,
) -> String {
    if opts.preserve_absolute_paths && is_absolute_specifier(original_spec) {
        return forward_slashes(from_path.display().to_string());
    }
    forward_slashes(relative_path(relative_to, from_path).display().to_string())
}

fn forward_slashes(input: String) -> String {
    if input.contains('\\') { input.replace('\\', "/") } else { input }
}

/// `true` for an absolute spec: a leading `/` or a `<letter>:` drive
/// prefix (`/^\/|^[A-Z]:/i`).
fn is_absolute_specifier(spec: &str) -> bool {
    let mut chars = spec.chars();
    match chars.next() {
        Some('/') => true,
        Some(c) if c.is_ascii_alphabetic() => chars.next() == Some(':'),
        _ => false,
    }
}

fn strip_tilde_prefix(spec: &str) -> Option<&str> {
    spec.strip_prefix("~/")
}

/// Resolve an unambiguous local tarball specifier to the regular file
/// inspected by the local resolver. Returns `None` for directories,
/// ambiguous bare specifiers, and non-local tarball URLs.
#[must_use]
pub fn local_tarball_path(bare: &str, project_dir: &Path) -> Option<PathBuf> {
    if !(bare.starts_with("file:") || is_filespec(bare)) || !is_tarball_filename(bare) {
        return None;
    }
    let wanted = WantedLocalDependency { bare_specifier: bare.to_string(), injected: false };
    let spec = if bare.starts_with("file:") {
        parse_local_scheme(&wanted, project_dir, project_dir, ParseOptions::default())
            .ok()
            .flatten()
    } else {
        parse_local_path(&wanted, project_dir, project_dir, ParseOptions::default())
    }?;
    (matches!(spec.kind, LocalSpecKind::File) && spec.fetch_spec.is_file()).then_some(
        spec.fetch_spec,
    )
}

/// Resolve a `file:` specifier to the path the local resolver reads: the
/// package directory, or the tarball file. Returns `None` for any other
/// specifier.
#[must_use]
pub fn local_file_path(bare: &str, project_dir: &Path) -> Option<PathBuf> {
    if !bare.starts_with("file:") {
        return None;
    }
    let wanted = WantedLocalDependency { bare_specifier: bare.to_string(), injected: false };
    parse_local_scheme(&wanted, project_dir, project_dir, ParseOptions::default())
        .ok()
        .flatten()
        .map(|spec| spec.fetch_spec)
}

fn contains_path_sep(bare: &str) -> bool {
    bare.contains(std::path::MAIN_SEPARATOR) || bare.contains('/')
}
