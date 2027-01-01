//! The subset of
//! [`hosted-git-info`](https://github.com/npm/hosted-git-info/tree/v4.1.0)
//! that pacquet uses. v4.1.0 is the major pinned in the
//! root `package.json` (catalog entry `hosted-git-info: ^4.1.0`) and is
//! what `node_modules/hosted-git-info/` ships.
//!
//! Deliberate deviations from upstream hosted-git-info:
//!
//! - The GitLab tarball template emits `/-/archive/<ref>/<project>-<ref>.tar.gz`
//!   directly. Upstream hosted-git-info still emits the
//!   `/api/v4/projects/<user>%2F<project>/repository/archive.tar.gz`
//!   form; pacquet uses the override, not the raw template.
//! - The gist `https` and `git` forms keep URL-embedded credentials, as
//!   GitHub's do. Upstream's gist templates drop them, which would strip
//!   the credentials from the URL `git ls-remote` reaches.
//! - An ownerless gist file URL, `https://gist.github.com/<id>/raw/…`, is
//!   rejected. Upstream reads it as the gist `raw`.
//! - `<type>://<owner>/<project>` shortcuts keep the owner. Upstream drops it.
//! - `browse` / `bugs` / `file` templates are not implemented.

mod url_parse;
use url_parse::{
    correct_protocol,
    extract_auth,
    host_segments,
    is_github_shorthand,
    parse_git_url,
    shortcut_segments,
};

use percent_encoding::{
    AsciiSet,
    NON_ALPHANUMERIC,
    utf8_percent_encode,
};
use std::fmt;

/// The characters JavaScript's `encodeURIComponent` escapes.
const URI_COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');

/// The host families pacquet recognises. Mirrors upstream's
/// `gitHosts` keys at
/// <https://github.com/npm/hosted-git-info/blob/v4.1.0/git-host-info.js>.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostedGitType {
    Github,
    Gitlab,
    Bitbucket,
    /// A gist is addressed by its id alone: every URL form omits
    /// [`HostedGit::user`], which a gist URL may or may not carry.
    Gist,
}

impl HostedGitType {
    fn domain(self) -> &'static str {
        match self {
            HostedGitType::Github => "github.com",
            HostedGitType::Gitlab => "gitlab.com",
            HostedGitType::Bitbucket => "bitbucket.org",
            HostedGitType::Gist => "gist.github.com",
        }
    }

    fn shortcut_prefix(self) -> &'static str {
        match self {
            HostedGitType::Github => "github",
            HostedGitType::Gitlab => "gitlab",
            HostedGitType::Bitbucket => "bitbucket",
            HostedGitType::Gist => "gist",
        }
    }

    fn from_shortcut(scheme: &str) -> Option<HostedGitType> {
        match scheme {
            "github" => Some(HostedGitType::Github),
            "gitlab" => Some(HostedGitType::Gitlab),
            "bitbucket" => Some(HostedGitType::Bitbucket),
            "gist" => Some(HostedGitType::Gist),
            _ => None,
        }
    }

    fn from_domain(host: &str) -> Option<HostedGitType> {
        // Strip leading `www.` to match upstream's
        // `parsed.hostname.startsWith('www.') ? parsed.hostname.slice(4) : parsed.hostname`.
        let host = host.strip_prefix("www.").unwrap_or(host);
        match host {
            "github.com" => Some(HostedGitType::Github),
            "gitlab.com" => Some(HostedGitType::Gitlab),
            "bitbucket.org" => Some(HostedGitType::Bitbucket),
            "gist.github.com" => Some(HostedGitType::Gist),
            _ => None,
        }
    }

    fn supports_protocol(self, proto: &str) -> bool {
        match self {
            // gitHosts.github.protocols
            HostedGitType::Github => {
                matches!(proto, "git" | "http" | "git+ssh" | "git+https" | "ssh" | "https")
            }
            // gitHosts.gitlab.protocols and gitHosts.bitbucket.protocols
            HostedGitType::Gitlab | HostedGitType::Bitbucket => {
                matches!(proto, "git+ssh" | "git+https" | "ssh" | "https")
            }
            // gitHosts.gist.protocols
            HostedGitType::Gist => {
                matches!(proto, "git" | "git+ssh" | "git+https" | "ssh" | "https")
            }
        }
    }
}

/// Parsed git host info. Mirrors upstream's `GitHost` instance fields
/// (sans the unused `default` / `opts` slots).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedGit {
    pub host_type: HostedGitType,
    pub user: String,
    pub auth: Option<String>,
    pub project: String,
    pub committish: Option<String>,
    /// The original protocol the URL came in with. Drives the
    /// "default representation" upstream picks for `toString` /
    /// `shortcut` round-trips.
    default_representation: Representation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Representation {
    Shortcut,
    Sshurl,
    Https,
    Git,
    Http,
}

/// What follows `/tree/` in a GitHub URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TreePath {
    /// A ref, which may contain slashes.
    Ref,
    /// A ref of one segment, then a directory in the repository.
    RefAndDirectory,
}

/// What [`HostedGit::synthesized_package_name`] puts between the groups
/// of a nested GitLab path. An npm name may carry it; a GitLab group
/// path, which holds only letters, digits, `_`, `-`, and `.`, may not.
const SUBGROUP_SEPARATOR: &str = "~";

/// Per-call options for the `_fill`-style URL templates.
#[derive(Debug, Default, Clone, Copy)]
pub struct HostedOpts {
    /// Drop the trailing `#<committish>` segment.
    pub no_committish: bool,
    /// Strip the leading `git+` from `https` / `ssh` outputs.
    pub no_git_plus: bool,
}

impl HostedGit {
    /// Convenience: build options that omit the committish.
    #[must_use]
    pub fn no_committish() -> HostedOpts {
        HostedOpts { no_committish: true, no_git_plus: false }
    }

    /// Convenience: drop both `#commit` and the `git+` prefix.
    #[must_use]
    pub fn no_committish_no_git_plus() -> HostedOpts {
        HostedOpts { no_committish: true, no_git_plus: true }
    }
}

impl HostedGit {
    /// Recognise a git URL the way upstream's
    /// [`fromUrl`](https://github.com/npm/hosted-git-info/blob/v4.1.0/index.js#L29-L41)
    /// does.
    ///
    /// Returns `None` when the input names a host pacquet doesn't
    /// recognise (Gitea, self-hosted GitLab, a generic
    /// `git+file://…`, ...), the project is missing, or the URL parses
    /// to an unsupported shape (e.g. a bitbucket `/get/…` archive
    /// URL, upstream's `extract` returns undefined for those and
    /// pacquet mirrors it).
    #[must_use]
    pub fn from_url(giturl: &str) -> Option<HostedGit> {
        Self::parse(giturl, TreePath::Ref)
    }

    fn parse(giturl: &str, tree_path: TreePath) -> Option<HostedGit> {
        if giturl.is_empty() {
            return None;
        }
        // GitHub shorthand: prepend `github:` and run through the
        // shortcut path. Mirrors upstream's
        // `isGitHubShorthand(giturl) ? 'github:' + giturl : correctProtocol(giturl)`.
        let normalised = if is_github_shorthand(giturl) {
            format!("github:{giturl}")
        } else {
            correct_protocol(giturl)
        };

        let mut parsed = parse_git_url(&normalised)?;
        // Look up host: shortcut first (so `github://...` wins over the
        // host's full URL parsing), then by domain.
        let shortcut_type = HostedGitType::from_shortcut(&parsed.scheme);
        let domain_type = parsed.host.as_deref().and_then(HostedGitType::from_domain);
        let host_type = shortcut_type.or(domain_type)?;

        let segments = if shortcut_type.is_some() {
            shortcut_segments(host_type, &parsed)
        } else {
            if host_type == HostedGitType::Github && tree_path == TreePath::RefAndDirectory {
                parsed.drop_tree_directory();
            }
            host_segments(host_type, &parsed)?
        };

        if segments.project.is_empty() {
            return None;
        }

        Some(HostedGit {
            host_type,
            user: segments.user,
            auth: extract_auth(&parsed),
            project: segments.project,
            committish: segments.committish,
            default_representation: segments.representation,
        })
    }

    /// The package name for a repository that ships no `package.json`
    /// of its own: `@<user>/<project>`.
    ///
    /// A project name is unique only within its owner, so the owner has
    /// to be part of the name for two repositories that share a project
    /// name to coexist in one `node_modules`. The name is lowercased,
    /// because a host reads `Owner/Repo` and `owner/repo` as the same
    /// repository while npm names are case-sensitive. A GitLab project
    /// nested in subgroups arrives with its groups joined by `/`, which
    /// a scope cannot hold; they join with `~`, which a group path
    /// cannot contain, so a nested path cannot be spelled by a group
    /// name. A shortcut naming no owner keeps the bare project name, and
    /// so does a gist, whose id is unique on its own.
    #[must_use]
    pub fn synthesized_package_name(&self) -> String {
        if self.user.is_empty() || self.host_type == HostedGitType::Gist {
            return self.project.to_ascii_lowercase();
        }
        format!("@{}/{}", self.user.replace('/', SUBGROUP_SEPARATOR), self.project)
            .to_ascii_lowercase()
    }

    /// Whether the URL forms name a whole repository. They do not for a
    /// shortcut with no owner, such as `github:skills`. A gist needs no owner.
    #[must_use]
    pub fn names_repository(&self) -> bool {
        !self.user.is_empty() || self.host_type == HostedGitType::Gist
    }

    /// The `<user>/<project>` path every URL form shares, or the bare
    /// project id for a gist.
    fn repo_path(&self) -> String {
        if self.host_type == HostedGitType::Gist {
            return self.project.clone();
        }
        format!("{}/{}", self.user, self.project)
    }

    /// Shorthand `<type>:<user>/<project>[#committish]`. Mirrors
    /// upstream's `shortcuttemplate`.
    #[must_use]
    pub fn shortcut(&self, opts: HostedOpts) -> String {
        let mut out = format!("{}:{}", self.host_type.shortcut_prefix(), self.repo_path());
        if !opts.no_committish
            && let Some(ref c) = self.committish
        {
            out.push('#');
            out.push_str(c);
        }
        out
    }

    /// `git+https://[auth@]<domain>/<user>/<project>.git[#committish]`,
    /// optionally stripped of `git+`. Mirrors upstream's
    /// `httpstemplate` (gitlab and github share the same shape).
    #[must_use]
    pub fn https(&self, opts: HostedOpts) -> Option<String> {
        let auth = self.auth
            .as_deref()
            .map(|a| format!("{a}@"))
            .unwrap_or_default();
        let mut out = format!(
            "git+https://{auth}{domain}/{path}.git",
            domain = self.host_type.domain(),
            path = self.repo_path(),
        );
        if !opts.no_committish
            && let Some(ref c) = self.committish
        {
            out.push('#');
            out.push_str(c);
        }
        if opts.no_git_plus
            && let Some(stripped) = out.strip_prefix("git+")
        {
            out = stripped.to_string();
        }
        Some(out)
    }

    /// [`from_url`](Self::from_url) for a manifest's `repository` field, where
    /// a GitHub `/tree/<ref>/<path>` URL usually points at a package's
    /// directory. Only the first segment after `/tree/` is the ref, while
    /// `from_url` also accepts a branch name that contains slashes.
    fn from_repository_field(giturl: &str) -> Option<HostedGit> {
        Self::parse(giturl, TreePath::RefAndDirectory)
    }

    /// Package documentation URL matching normalize-package-data.
    #[must_use]
    pub fn package_docs_url(giturl: &str) -> Option<String> {
        Self::from_repository_field(giturl).map(|hosted| hosted.docs())
    }

    fn docs(&self) -> String {
        let separator = match self.host_type {
            HostedGitType::Github | HostedGitType::Gitlab => "tree",
            HostedGitType::Bitbucket => "src",
            // Upstream's gist `docstemplate`: no tree segment and no `#readme`.
            HostedGitType::Gist => {
                let mut out = format!("https://gist.github.com/{}", self.project);
                if let Some(committish) = &self.committish {
                    out.push('/');
                    out.extend(utf8_percent_encode(committish, URI_COMPONENT));
                }
                return out;
            }
        };
        if let Some(committish) = &self.committish {
            return format!(
                "https://{domain}/{user}/{project}/{separator}/{committish}#readme",
                domain = self.host_type.domain(),
                user = self.user,
                project = self.project,
                committish = utf8_percent_encode(committish, URI_COMPONENT),
            );
        }
        format!(
            "https://{domain}/{user}/{project}#readme",
            domain = self.host_type.domain(),
            user = self.user,
            project = self.project,
        )
    }

    /// `git@<domain>:<user>/<project>.git[#committish]`. Mirrors
    /// upstream's `sshtemplate`.
    #[must_use]
    pub fn ssh(&self, opts: HostedOpts) -> Option<String> {
        let mut out = format!(
            "git@{domain}:{path}.git",
            domain = self.host_type.domain(),
            path = self.repo_path(),
        );
        if !opts.no_committish
            && let Some(ref c) = self.committish
        {
            out.push('#');
            out.push_str(c);
        }
        Some(out)
    }

    /// `git+ssh://git@<domain>/<user>/<project>.git[#committish]`.
    /// Mirrors upstream's `sshurltemplate`.
    #[must_use]
    pub fn sshurl(&self, opts: HostedOpts) -> Option<String> {
        let mut out = format!(
            "git+ssh://git@{domain}/{path}.git",
            domain = self.host_type.domain(),
            path = self.repo_path(),
        );
        if !opts.no_committish
            && let Some(ref c) = self.committish
        {
            out.push('#');
            out.push_str(c);
        }
        if opts.no_git_plus
            && let Some(stripped) = out.strip_prefix("git+")
        {
            out = stripped.to_string();
        }
        Some(out)
    }

    /// `git://[auth@]<domain>/<user>/<project>.git[#committish]`. Mirrors
    /// upstream's `gittemplate`, which only GitHub and gist define.
    fn git(&self) -> Option<String> {
        if !matches!(self.host_type, HostedGitType::Github | HostedGitType::Gist) {
            return None;
        }
        let auth = self.auth
            .as_deref()
            .map(|auth| format!("{auth}@"))
            .unwrap_or_default();
        let mut out = format!(
            "git://{auth}{domain}/{path}.git",
            domain = self.host_type.domain(),
            path = self.repo_path(),
        );
        if let Some(committish) = &self.committish {
            out.push('#');
            out.push_str(committish);
        }
        Some(out)
    }

    /// The `repository.url` that `npm pkg fix` writes for `giturl`:
    /// [`https`](Self::https) when the input was a shortcut, otherwise the
    /// form of the input's own protocol, as upstream's `toString` renders
    /// it. Mirrors the `fixRepositoryField` step of
    /// [`@npmcli/package-json`](https://github.com/npm/package-json/blob/v7.0.5/lib/normalize.js).
    ///
    /// Returns `None` when the host is not recognised, the repository has no
    /// owner, or the host has no URL form for that protocol.
    #[must_use]
    pub fn normalized_repository_url(giturl: &str) -> Option<String> {
        let mut hosted = Self::from_repository_field(giturl)?;
        if !hosted.names_repository() {
            return None;
        }
        // Upstream's gist templates drop credentials; see the module docs for
        // why `https` and `git` keep them.
        if hosted.host_type == HostedGitType::Gist {
            hosted.auth = None;
        }
        let opts = HostedOpts::default();
        match hosted.default_representation {
            Representation::Shortcut | Representation::Https => hosted.https(opts),
            // Upstream has no `http` template, so `toString` falls back to `sshurl`.
            Representation::Sshurl | Representation::Http => hosted.sshurl(opts),
            Representation::Git => hosted.git(),
        }
    }

    /// Host-specific tarball URL. Mirrors upstream's `tarballtemplate`
    /// per host, with one deviation: GitLab uses the
    /// `/-/archive/<ref>/<project>-<ref>.tar.gz` shape instead of the
    /// upstream template.
    ///
    /// Returns `None` when no committish is set; every supported host
    /// uses an explicit ref or the literal `HEAD` / `master` placeholder
    /// from upstream's template. Pacquet only ever invokes
    /// `tarball()` after the git resolver has pinned
    /// the commit, so the `None` here is precautionary.
    #[must_use]
    pub fn tarball(&self, opts: HostedOpts) -> Option<String> {
        // Upstream `tarball()` overrides `noCommittish: false`; even
        // when the caller asks to drop the committish elsewhere, the
        // tarball needs a ref. Pacquet mirrors that policy: ignore
        // `opts.no_committish` here.
        let _ = opts;
        let committish = self.committish.as_deref()?;
        let encoded_committish = utf8_percent_encode(committish, URI_COMPONENT);
        Some(match self.host_type {
            HostedGitType::Github => format!(
                "https://codeload.github.com/{user}/{project}/tar.gz/{ref}",
                user = self.user,
                project = self.project,
                r#ref = encoded_committish,
            ),
            HostedGitType::Bitbucket => format!(
                "https://bitbucket.org/{user}/{project}/get/{ref}.tar.gz",
                user = self.user,
                project = self.project,
                r#ref = encoded_committish,
            ),
            HostedGitType::Gitlab => format!(
                "https://gitlab.com/{user}/{project}/-/archive/{ref}/{project}-{ref}.tar.gz",
                user = self.user,
                project = self.project,
                r#ref = encoded_committish,
            ),
            HostedGitType::Gist => format!(
                "https://codeload.github.com/gist/{project}/tar.gz/{ref}",
                project = self.project,
                r#ref = encoded_committish,
            ),
        })
    }
}

impl fmt::Display for HostedGit {
    /// Mirrors upstream's `toString`: emit the URL form matching the
    /// default representation; fall back to `sshurl` when the default
    /// isn't a render-able URL (e.g. `shortcut`).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let opts = HostedOpts::default();
        let rendered = match self.default_representation {
            Representation::Sshurl => self.sshurl(opts),
            Representation::Https | Representation::Http | Representation::Git => self.https(opts),
            Representation::Shortcut => Some(self.shortcut(opts)),
        };
        let rendered = rendered.unwrap_or_else(|| self.shortcut(opts));
        f.write_str(&rendered)
    }
}

#[cfg(test)]
mod tests;
