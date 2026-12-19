//! Ref-resolution helpers, plus the [`GitCommandRunner`] capability seam the
//! production runner plugs into.

use std::{
    collections::{
        BTreeSet,
        HashMap,
    },
    future::Future,
    pin::Pin,
};

use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use node_semver::{
    Range,
    Version,
};
use pnpm_network::redact_and_sanitize;

/// Capability seam for `git ls-remote`.
///
/// Real installs supply an impl that shells out to the system `git`
/// binary via `tokio::process::Command`; tests supply a fake that
/// returns canned stdout for a given (repo, args) pair.
pub trait GitCommandRunner: Send + Sync {
    /// Invoke `git ls-remote <repo> [<ref> <ref>^{}]` (or
    /// `git ls-remote <repo>` when `ref_` is `None`) and return the
    /// captured stdout on success.
    fn ls_remote<'a>(
        &'a self,
        repo: &'a str,
        ref_: Option<&'a str>,
    ) -> Pin<Box<dyn Future<Output = Result<String, GitRunError>> + Send + 'a>>;
}

/// Error from a [`GitCommandRunner::ls_remote`] invocation. Returned
/// verbatim through [`GitResolveRefError::Runner`].
#[derive(Debug, Display, Error, Diagnostic)]
#[display("git ls-remote failed: {message}")]
#[diagnostic(code(ERR_PNPM_GIT_LS_REMOTE_FAILED))]
pub struct GitRunError {
    pub message: String,
}

/// Errors raised by [`resolve_ref`].
#[derive(Debug, Display, Error, Diagnostic)]
pub enum GitResolveRefError {
    /// `git ls-remote` failed.
    Runner(#[error(source)] GitRunError),

    /// `ERR_PNPM_GIT_AMBIGUOUS_REF`. Raised when a partial commit
    /// reference resolves to a commit whose hash does not start with
    /// the reference (the resolver picked a branch / tag whose tip
    /// happened to match the prefix).
    #[display("resolved commit {commit} from commit-ish reference {ref_}")]
    #[diagnostic(code(ERR_PNPM_GIT_AMBIGUOUS_REF))]
    AmbiguousRef {
        #[error(not(source))]
        ref_: String,
        #[error(not(source))]
        commit: String,
    },

    /// Plain `Could not resolve <ref> to a commit of <repo>.` error. The repo
    /// is redacted: a specifier can carry `user:pass@` credentials, which the
    /// resolution URL keeps.
    #[display("Could not resolve {ref_} to a commit of {repo}.")]
    UnknownRef {
        #[error(not(source))]
        ref_: String,
        #[error(not(source))]
        repo: String,
    },

    /// `Could not resolve <range> to a commit of <repo>. Available
    /// versions are: <v1>, <v2>` error.
    #[display(
        "Could not resolve {range} to a commit of {repo}. Available versions are: {available}"
    )]
    UnknownRange {
        #[error(not(source))]
        range: String,
        #[error(not(source))]
        repo: String,
        #[error(not(source))]
        available: String,
    },
}

/// Pin a git reference to a commit SHA.
pub async fn resolve_ref<Runner: GitCommandRunner + ?Sized>(
    runner: &Runner,
    repo: &str,
    ref_: &str,
    range: Option<&str>,
) -> Result<String, GitResolveRefError> {
    let looks_committish = is_committish(ref_);
    // Git prints object ids in lowercase, so a hash is matched against
    // `ls-remote` output and recorded in that case.
    let commit_prefix = ref_.to_ascii_lowercase();
    // A full SHA-1 hash skips the round trip to the remote. Longer hex can't:
    // only the remote's object format says whether it is a commit hash.
    if looks_committish && ref_.len() == 40 {
        return Ok(commit_prefix);
    }
    // Pass `None` for the ref filter when either `range` is set or the
    // ref looks like a committish: there is no single canonical ref
    // name to filter on in those cases.
    let filter = if range.is_some() || looks_committish { None } else { Some(ref_) };
    let refs = get_repo_refs(runner, repo, filter).await.map_err(GitResolveRefError::Runner)?;
    let committish = looks_committish && can_be_commit_hash(ref_, &refs);
    if committish && ref_.len() == 64 {
        return Ok(commit_prefix);
    }
    let commit_prefix = committish.then_some(commit_prefix.as_str());
    let commit = resolve_ref_from_refs(&refs, repo, ref_, commit_prefix, range)?;
    if let Some(commit_prefix) = enforced_commit_prefix(ref_, commit_prefix, range)
        && !commit.starts_with(commit_prefix)
    {
        return Err(GitResolveRefError::AmbiguousRef { ref_: ref_.to_string(), commit });
    }
    Ok(commit)
}

/// The commit prefix the resolved commit must start with. Without a range, a
/// tip that does not start with an uppercase reference matched it by name,
/// as `ls-remote` prints no uppercase hash, so that name is not checked.
fn enforced_commit_prefix<'prefix>(
    ref_: &str,
    commit_prefix: Option<&'prefix str>,
    range: Option<&str>,
) -> Option<&'prefix str> {
    commit_prefix.filter(|commit_prefix| range.is_some() || *commit_prefix == ref_)
}

/// Read all matching refs from a git repository.
pub async fn get_repo_refs<Runner: GitCommandRunner + ?Sized>(
    runner: &Runner,
    repo: &str,
    ref_: Option<&str>,
) -> Result<HashMap<String, String>, GitRunError> {
    let stdout = runner.ls_remote(repo, ref_).await?;
    Ok(parse_ls_remote(&stdout))
}

/// `true` when `ref` is a 7-64-character hex string in either letter case,
/// the shape of a SHA-1 or SHA-256 commit hash, abbreviated or full.
fn is_committish(ref_: &str) -> bool {
    (7..=64).contains(&ref_.len()) && ref_.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Whether `ref_`, a hex string, can be a commit hash of the remote
/// that listed `refs`. Past 40 characters it cannot in a SHA-1 repository,
/// where it is a branch or tag name. A remote that lists no refs has no
/// branch or tag to name.
fn can_be_commit_hash(ref_: &str, refs: &HashMap<String, String>) -> bool {
    ref_.len() <= 40 || !lists_sha1_commits(refs)
}

/// Whether `refs`, as [`get_repo_refs`] reads them, come from a SHA-1
/// repository.
fn lists_sha1_commits(refs: &HashMap<String, String>) -> bool {
    refs.values()
        .any(|commit| commit.len() == 40)
}

/// Parse the `git ls-remote` stdout into `{ ref_name -> commit_sha }`.
fn parse_ls_remote(stdout: &str) -> HashMap<String, String> {
    let mut refs = HashMap::new();
    for line in stdout.split('\n') {
        if line.is_empty() {
            continue;
        }
        if let Some((commit, ref_name)) = line.split_once('\t') {
            refs.insert(ref_name.to_string(), commit.to_string());
        }
    }
    refs
}

fn resolve_ref_from_refs(
    refs: &HashMap<String, String>,
    repo: &str,
    ref_: &str,
    commit_prefix: Option<&str>,
    range: Option<&str>,
) -> Result<String, GitResolveRefError> {
    let Some(range) = range else {
        return resolve_exact_ref(refs, ref_, commit_prefix)
            .ok_or_else(|| GitResolveRefError::UnknownRef {
                ref_: ref_.to_string(),
                repo: redact_and_sanitize(repo),
            });
    };
    resolve_range(refs, repo, range)
}

/// Exact-ref lookup, in priority order, falling back for a `commit_prefix` to
/// the one ref tip starting with it.
fn resolve_exact_ref(
    refs: &HashMap<String, String>,
    ref_: &str,
    commit_prefix: Option<&str>,
) -> Option<String> {
    let lookup_keys = [
        ref_.to_string(),
        format!("refs/{ref_}"),
        format!("refs/tags/{ref_}^{{}}"),
        format!("refs/tags/{ref_}"),
        format!("refs/heads/{ref_}"),
    ];
    if let Some(commit) = lookup_keys
        .iter()
        .find_map(|key| refs.get(key))
    {
        return Some(commit.clone());
    }
    let commit_prefix = commit_prefix?;
    // Dedupe across multiple refs that point at the same commit
    // (`refs/heads/main` and `refs/tags/v1` may both point at the same SHA);
    // an ambiguous prefix resolves to nothing.
    let mut matches: BTreeSet<&String> = refs
        .values()
        .filter(|value| value.starts_with(commit_prefix))
        .collect();
    if matches.len() != 1 {
        return None;
    }
    matches.pop_first().cloned()
}

/// Semver range: walk the version tags and return the commit of the highest
/// one the range satisfies.
fn resolve_range(
    refs: &HashMap<String, String>,
    repo: &str,
    range: &str,
) -> Result<String, GitResolveRefError> {
    let v_tags = version_tags(refs);
    let unknown_range = || GitResolveRefError::UnknownRange {
        range: range.to_string(),
        repo: redact_and_sanitize(repo),
        available: v_tags
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .join(", "),
    };

    let parsed_range = Range::parse(range).map_err(|_| unknown_range())?;
    resolve_v_tags(&v_tags, &parsed_range)
        .and_then(|tag| {
            refs.get(&format!("refs/tags/{tag}^{{}}"))
                .or_else(|| refs.get(&format!("refs/tags/{tag}")))
                .cloned()
        })
        .ok_or_else(unknown_range)
}

/// The tag refs shaped like `v?<n.n.n>(-...|+...)?`, deduped and stripped of
/// their `refs/tags/` prefix and `^{}` suffix.
fn version_tags(refs: &HashMap<String, String>) -> BTreeSet<String> {
    refs.keys()
        .filter(|key| looks_like_version_tag(key))
        .filter_map(|key| key.strip_prefix("refs/tags/"))
        .map(|tag| tag.strip_suffix("^{}").unwrap_or(tag))
        .filter(|tag| Version::parse(tag).is_ok() || Version::parse(strip_v(tag)).is_ok())
        .map(str::to_string)
        .collect()
}

fn strip_v(tag: &str) -> &str {
    tag.strip_prefix('v').unwrap_or(tag)
}

/// `true` when `key` is shaped like `refs/tags/v?<n.n.n>(...)?(^\{\})?`.
fn looks_like_version_tag(key: &str) -> bool {
    let Some(rest) = key.strip_prefix("refs/tags/") else { return false };
    let rest = rest.strip_suffix("^{}").unwrap_or(rest);
    let rest = strip_v(rest);
    // Must start with `\d+\.\d+\.\d+`. The semver parser is lenient
    // about trailing prerelease/build content, so we only need to
    // gate the numeric prefix.
    let mut chars = rest.chars().peekable();
    for _ in 0..3 {
        let mut saw_digit = false;
        while matches!(chars.peek(), Some(c) if c.is_ascii_digit()) {
            chars.next();
            saw_digit = true;
        }
        if !saw_digit {
            return false;
        }
        // Between the three groups we expect a `.`; after the third
        // group anything (or nothing) goes.
        if chars.peek() == Some(&'.') {
            chars.next();
        } else {
            // ok only if we've consumed all three groups
        }
    }
    true
}

/// Return the highest tag in `tags` that satisfies `range`, parsing
/// tags leniently (with or without a leading `v`).
fn resolve_v_tags(tags: &BTreeSet<String>, range: &Range) -> Option<String> {
    let mut best: Option<(Version, String)> = None;
    for tag in tags {
        let parsed = Version::parse(tag)
            .or_else(|_| Version::parse(strip_v(tag)))
            .ok()?;
        if range.satisfies(&parsed) {
            match best {
                Some((ref best_v, _)) if best_v >= &parsed => {}
                _ => best = Some((parsed, tag.clone())),
            }
        }
    }
    best.map(|(_, tag)| tag)
}

#[cfg(test)]
mod tests;
