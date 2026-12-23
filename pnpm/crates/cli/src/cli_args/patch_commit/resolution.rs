use super::{
    PatchCommitError,
    patched_identity,
    resolve_path,
};
use crate::cli_args::patch_state::{
    EditDirState,
    read_all_edit_dir_states,
    read_edit_dir_state,
};
use pnpm_resolving_parse_wanted_dependency::{
    ParsedWantedDependency,
    parse_wanted_dependency,
};
use std::{
    collections::BTreeMap,
    path::{
        Path,
        PathBuf,
    },
};

pub(super) struct ResolvedPatchDir {
    pub(super) patch_dir: PathBuf,
    pub(super) state_value: EditDirState,
}

pub(super) fn resolve_patch_dir(
    dir: &Path,
    modules_dir: &Path,
    extra_modules_dirs: &[PathBuf],
    user_param: &Path,
) -> Result<ResolvedPatchDir, PatchCommitError> {
    if let Some(resolved) = resolve_direct_path(dir, modules_dir, extra_modules_dirs, user_param)? {
        return Ok(resolved);
    }

    if let Some(resolved) = find_in_modules_dirs(modules_dir, extra_modules_dirs, user_param)? {
        return Ok(resolved);
    }

    fallback_direct_path(modules_dir, extra_modules_dirs, resolve_path(dir, user_param))
}

fn find_in_modules_dirs(
    primary_modules_dir: &Path,
    extra_modules_dirs: &[PathBuf],
    user_param: &Path,
) -> Result<Option<ResolvedPatchDir>, PatchCommitError> {
    let query_str = user_param.to_string_lossy();
    let query = PatchQuery::new(&query_str);
    let mut combined = MatchBuckets::default();
    let mut seen = std::collections::HashSet::new();
    for modules_dir in
        std::iter::once(primary_modules_dir).chain(extra_modules_dirs.iter().map(PathBuf::as_path))
    {
        if !seen.insert(modules_dir) {
            continue;
        }
        let all_states =
            read_all_edit_dir_states(modules_dir).map_err(PatchCommitError::StateFile)?;
        if all_states.is_empty() {
            continue;
        }
        let buckets = collect_matches(all_states, modules_dir, &query);
        combined.exact.extend(buckets.exact);
        combined.name.extend(buckets.name);
    }
    pick_candidate(&query_str, combined)
}

fn resolve_direct_path(
    dir: &Path,
    modules_dir: &Path,
    extra_modules_dirs: &[PathBuf],
    user_param: &Path,
) -> Result<Option<ResolvedPatchDir>, PatchCommitError> {
    let direct_path = resolve_path(dir, user_param);
    if direct_path.is_dir()
        && let Some(state_value) =
            read_edit_dir_state_with_fallback(modules_dir, extra_modules_dirs, &direct_path)?
    {
        let _ = patched_identity(&direct_path)?;
        return Ok(Some(ResolvedPatchDir { patch_dir: direct_path, state_value }));
    }
    Ok(None)
}

fn fallback_direct_path(
    modules_dir: &Path,
    extra_modules_dirs: &[PathBuf],
    direct_path: PathBuf,
) -> Result<ResolvedPatchDir, PatchCommitError> {
    let state_value =
        read_edit_dir_state_with_fallback(modules_dir, extra_modules_dirs, &direct_path)?
            .ok_or_else(|| PatchCommitError::InvalidPatchDir { patch_dir: direct_path.clone() })?;
    let _ = patched_identity(&direct_path)?;

    Ok(ResolvedPatchDir { patch_dir: direct_path, state_value })
}

fn read_edit_dir_state_with_fallback(
    modules_dir: &Path,
    extra_modules_dirs: &[PathBuf],
    direct_path: &Path,
) -> Result<Option<EditDirState>, PatchCommitError> {
    if let Some(state_value) =
        read_edit_dir_state(modules_dir, direct_path).map_err(PatchCommitError::StateFile)?
    {
        return Ok(Some(state_value));
    }
    if let Some(patches_dir) = direct_path.parent()
        && patches_dir.file_name() == Some(std::ffi::OsStr::new(".pnpm_patches"))
        && let Some(inferred_modules_dir) = patches_dir.parent()
        && let Some(state_value) = read_edit_dir_state(inferred_modules_dir, direct_path)
            .map_err(PatchCommitError::StateFile)?
    {
        return Ok(Some(state_value));
    }
    for extra_modules_dir in extra_modules_dirs {
        if let Some(state_value) = read_edit_dir_state(extra_modules_dir, direct_path)
            .map_err(PatchCommitError::StateFile)?
        {
            return Ok(Some(state_value));
        }
    }
    Ok(None)
}

enum MatchKind {
    None,
    NameOnly,
    Exact,
}

struct PatchQuery<'a> {
    raw: &'a str,
    parsed: ParsedWantedDependency,
}

impl<'a> PatchQuery<'a> {
    fn new(raw: &'a str) -> Self {
        Self { raw, parsed: parse_wanted_dependency(raw) }
    }

    fn matches_candidate(
        &self,
        candidate_path: &Path,
        patches_dir: &Path,
        state_value: &EditDirState,
        name: &str,
        version: &str,
    ) -> MatchKind {
        if self.is_exact_match(candidate_path, patches_dir, state_value, name, version) {
            return MatchKind::Exact;
        }
        if self.is_name_match(name, state_value) {
            return MatchKind::NameOnly;
        }
        MatchKind::None
    }

    fn is_exact_match(
        &self,
        candidate_path: &Path,
        patches_dir: &Path,
        state_value: &EditDirState,
        name: &str,
        version: &str,
    ) -> bool {
        if self.parsed.bare_specifier.is_some() && state_value.patched_pkg == self.raw {
            return true;
        }
        if self.matches_specifier(name, version) {
            return true;
        }
        if candidate_path.file_name().and_then(|file_name| file_name.to_str()) == Some(self.raw) {
            return true;
        }
        candidate_path
            .strip_prefix(patches_dir)
            .is_ok_and(|relative| relative.to_string_lossy() == self.raw)
    }

    fn matches_specifier(&self, name: &str, version: &str) -> bool {
        if format!("{name}@{version}") == self.raw {
            return true;
        }
        let Some(alias) = &self.parsed.alias else { return false };
        if alias != name {
            return false;
        }
        let Some(spec) = &self.parsed.bare_specifier else { return false };
        if spec == version {
            return true;
        }
        let (Ok(range), Ok(ver)) =
            (spec.parse::<node_semver::Range>(), version.parse::<node_semver::Version>())
        else {
            return false;
        };
        range.satisfies(&ver)
    }

    fn is_name_match(&self, name: &str, state_value: &EditDirState) -> bool {
        if self.parsed.bare_specifier.is_some() {
            return false;
        }
        name == self.raw
            || state_value.patched_pkg == self.raw
            || self.parsed.alias.as_deref() == Some(name)
    }
}

#[derive(Default)]
struct MatchBuckets {
    exact: Vec<(PathBuf, EditDirState)>,
    name: Vec<(PathBuf, EditDirState)>,
}

fn collect_matches(
    all_states: BTreeMap<String, EditDirState>,
    modules_dir: &Path,
    query: &PatchQuery<'_>,
) -> MatchBuckets {
    let patches_dir = modules_dir.join(".pnpm_patches");
    let mut buckets = MatchBuckets { exact: Vec::new(), name: Vec::new() };

    for (edit_dir_str, state_value) in all_states {
        let candidate_path = PathBuf::from(edit_dir_str);
        if !candidate_path.is_dir() {
            continue;
        }
        let Ok((name, version, _)) = patched_identity(&candidate_path) else {
            continue;
        };
        match query.matches_candidate(&candidate_path, &patches_dir, &state_value, &name, &version)
        {
            MatchKind::Exact => buckets.exact.push((candidate_path, state_value)),
            MatchKind::NameOnly => buckets.name.push((candidate_path, state_value)),
            MatchKind::None => {}
        }
    }

    buckets
}

fn pick_candidate(
    query_str: &str,
    buckets: MatchBuckets,
) -> Result<Option<ResolvedPatchDir>, PatchCommitError> {
    if let Some(candidate) = pick_from_bucket(query_str, buckets.exact)? {
        return Ok(Some(candidate));
    }
    pick_from_bucket(query_str, buckets.name)
}

fn pick_from_bucket(
    query_str: &str,
    bucket: Vec<(PathBuf, EditDirState)>,
) -> Result<Option<ResolvedPatchDir>, PatchCommitError> {
    let mut iter = bucket.into_iter();
    match (iter.next(), iter.next()) {
        (Some((patch_dir, state_value)), None) => {
            Ok(Some(ResolvedPatchDir { patch_dir, state_value }))
        }
        (Some(first), Some(second)) => {
            let mut candidates = vec![first.0, second.0];
            candidates.extend(iter.map(|(path, _)| path));
            Err(PatchCommitError::AmbiguousPatchTarget { query: query_str.to_string(), candidates })
        }
        (None, _) => Ok(None),
    }
}

pub(super) fn format_candidates(candidates: &[PathBuf]) -> String {
    let mut sorted: Vec<&PathBuf> = candidates.iter().collect();
    sorted.sort();
    sorted
        .iter()
        .map(|path| format!("  {}", path.display()))
        .collect::<Vec<_>>()
        .join("\n")
}
