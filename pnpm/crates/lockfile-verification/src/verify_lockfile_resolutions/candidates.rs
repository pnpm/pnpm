use std::{
    borrow::Cow,
    collections::{
        HashMap,
        hash_map::Entry,
    },
    fmt::Write as _,
};

use pnpm_lockfile::{
    PackageKey,
    VersionPart,
};

use super::{
    Arc,
    DEFAULT_CONCURRENCY,
    FuturesUnordered,
    Lockfile,
    LockfileResolution,
    PkgName,
    RenderedViolation,
    ReplacedCandidate,
    ReplacedEntries,
    ResolutionPolicyViolation,
    ResolutionVerification,
    ResolutionVerifier,
    Semaphore,
    StreamExt,
    VerifyCtx,
    VerifyError,
};

/// One `(name, version, resolution)` tuple deduplicated from
/// `lockfile.packages`.
pub(super) struct Candidate<'a> {
    pub(super) name: &'a PkgName,
    pub(super) version: Cow<'a, str>,
    pub(super) registry_name: Option<&'a str>,
    pub(super) resolution: &'a LockfileResolution,
}

pub(super) enum CandidateVerifiers<'a> {
    One([&'a dyn ResolutionVerifier; 1]),
    Many(Vec<&'a dyn ResolutionVerifier>),
}

impl<'a> CandidateVerifiers<'a> {
    fn as_slice(&self) -> &[&'a dyn ResolutionVerifier] {
        match self {
            Self::One(single) => single,
            Self::Many(list) => list,
        }
    }
}

pub(super) struct MatchedCandidate<'a> {
    pub(super) candidate: Candidate<'a>,
    pub(super) verifiers: CandidateVerifiers<'a>,
}

#[derive(Default)]
pub(super) struct CandidateSelection<'a> {
    pub(super) matched: Vec<MatchedCandidate<'a>>,
    pub(super) unmatched_entries: u64,
    pub(super) skipped_replaced: bool,
}

impl CandidateSelection<'_> {
    pub(super) fn total_entries(&self) -> u64 {
        self.unmatched_entries + self.matched.len() as u64
    }
}

#[derive(Clone, Copy)]
struct SeenEntry<'a> {
    build: &'a [node_semver::Identifier],
    resolution: &'a LockfileResolution,
}

enum SeenResolutions<'a> {
    One(SeenEntry<'a>),
    Many(Vec<SeenEntry<'a>>),
}

fn semver_build(version: &VersionPart) -> &[node_semver::Identifier] {
    match version {
        VersionPart::Semver(version) | VersionPart::RegistryQualified { version, .. } => {
            &version.build
        }
        VersionPart::File(_) | VersionPart::NonSemver(_) => &[],
    }
}

fn record_unique_resolution<'a>(
    seen: &mut HashMap<(&'a PkgName, &'a VersionPart), SeenResolutions<'a>>,
    key: &'a PackageKey,
    resolution: &'a LockfileResolution,
) -> bool {
    let build = semver_build(key.suffix.version());
    let candidate = SeenEntry { build, resolution };
    let slot = match seen.entry((&key.name, key.suffix.version())) {
        Entry::Vacant(slot) => {
            slot.insert(SeenResolutions::One(candidate));
            return true;
        }
        Entry::Occupied(slot) => slot.into_mut(),
    };
    match slot {
        SeenResolutions::One(existing)
            if existing.build == build && existing.resolution == resolution =>
        {
            false
        }
        SeenResolutions::One(existing) => {
            *slot = SeenResolutions::Many(vec![*existing, candidate]);
            true
        }
        SeenResolutions::Many(list)
            if list
                .iter()
                .any(|existing| existing.build == build && existing.resolution == resolution) =>
        {
            false
        }
        SeenResolutions::Many(list) => {
            list.push(candidate);
            true
        }
    }
}

fn format_version_borrowed<'a>(scratch: &'a mut String, key: &'a PackageKey) -> &'a str {
    match key.suffix.version() {
        VersionPart::NonSemver(raw) => raw.as_str(),
        VersionPart::Semver(version) | VersionPart::RegistryQualified { version, .. } => {
            scratch.clear();
            let _ = write!(scratch, "{version}");
            scratch.as_str()
        }
        VersionPart::File(path) => {
            scratch.clear();
            scratch.push_str("file:");
            scratch.push_str(path);
            scratch.as_str()
        }
    }
}

fn owned_version_cow<'a>(key: &'a PackageKey, formatted: &str) -> Cow<'a, str> {
    match key.suffix.version() {
        VersionPart::NonSemver(raw) if key.suffix.registry_qualified().is_none() => {
            Cow::Borrowed(raw.as_str())
        }
        _ => Cow::Owned(formatted.to_owned()),
    }
}

fn is_entry_replaced(
    replaced: Option<ReplacedEntries<'_>>,
    name: &PkgName,
    version: &str,
    registry_name: Option<&str>,
) -> bool {
    let Some(ReplacedEntries(is_replaced)) = replaced else { return false };
    is_replaced(ReplacedCandidate { name, version, registry_name })
}

fn matching_verifiers<'a>(
    resolution: &LockfileResolution,
    ctx: VerifyCtx<'_>,
    verifiers: &'a [Arc<dyn ResolutionVerifier>],
) -> Option<CandidateVerifiers<'a>> {
    let mut matched = verifiers
        .iter()
        .filter(|verifier| verifier.might_verify(resolution, ctx))
        .map(AsRef::as_ref);
    let first = matched.next()?;
    let Some(second) = matched.next() else {
        return Some(CandidateVerifiers::One([first]));
    };
    let mut many = Vec::with_capacity(verifiers.len());
    many.push(first);
    many.push(second);
    many.extend(matched);
    Some(CandidateVerifiers::Many(many))
}

/// Walk `lockfile.packages` and dedupe by
/// `(name, version, resolution)`.
#[cfg_attr(not(test), expect(dead_code, reason = "exercised directly by reporting unit tests"))]
pub(super) fn collect_candidates(lockfile: &Lockfile) -> Vec<Candidate<'_>> {
    let Some(packages) = lockfile.packages
        .as_ref()
        .filter(|pkgs| !pkgs.is_empty())
    else {
        return Vec::new();
    };
    let mut seen = HashMap::with_capacity(packages.len());
    let mut candidates = Vec::new();
    let mut scratch = String::new();
    for (key, metadata) in packages {
        if !record_unique_resolution(&mut seen, key, &metadata.resolution) {
            continue;
        }
        let registry_name = key.suffix.registry_qualified().map(|(registry_name, _)| registry_name);
        let version = owned_version_cow(key, format_version_borrowed(&mut scratch, key));
        candidates.push(Candidate {
            name: &key.name,
            version,
            registry_name,
            resolution: &metadata.resolution,
        });
    }
    candidates
}

#[derive(Default)]
struct CandidateCollector<'a> {
    matched: Vec<MatchedCandidate<'a>>,
    unmatched_entries: u64,
    skipped_replaced: bool,
    scratch_version: String,
}

impl<'a> CandidateCollector<'a> {
    fn visit_entry(
        &mut self,
        key: &'a PackageKey,
        resolution: &'a LockfileResolution,
        verifiers: &'a [Arc<dyn ResolutionVerifier>],
        replaced: Option<ReplacedEntries<'_>>,
    ) {
        let registry_name = key.suffix.registry_qualified().map(|(registry_name, _)| registry_name);
        let version = format_version_borrowed(&mut self.scratch_version, key);
        if is_entry_replaced(replaced, &key.name, version, registry_name) {
            self.skipped_replaced = true;
            return;
        }
        let ctx = VerifyCtx { name: &key.name, version, registry_name };
        let Some(entry_verifiers) = matching_verifiers(resolution, ctx, verifiers) else {
            self.unmatched_entries += 1;
            return;
        };
        self.matched.push(MatchedCandidate {
            candidate: Candidate {
                name: &key.name,
                version: owned_version_cow(key, version),
                registry_name,
                resolution,
            },
            verifiers: entry_verifiers,
        });
    }

    fn finish(self) -> CandidateSelection<'a> {
        CandidateSelection {
            matched: self.matched,
            unmatched_entries: self.unmatched_entries,
            skipped_replaced: self.skipped_replaced,
        }
    }
}

/// Walk `lockfile.packages`, deduplicating by `(name, version, resolution)`,
/// and construct candidates only for entries that at least one active verifier
/// `might_verify`.
pub(super) fn collect_matching_candidates<'a>(
    lockfile: &'a Lockfile,
    verifiers: &'a [Arc<dyn ResolutionVerifier>],
    replaced: Option<ReplacedEntries<'_>>,
) -> CandidateSelection<'a> {
    if verifiers.is_empty() && replaced.is_none() {
        return CandidateSelection::default();
    }
    let Some(packages) = lockfile.packages
        .as_ref()
        .filter(|pkgs| !pkgs.is_empty())
    else {
        return CandidateSelection::default();
    };
    let mut seen = HashMap::with_capacity(packages.len());
    let mut collector = CandidateCollector::default();
    for (key, metadata) in packages {
        if record_unique_resolution(&mut seen, key, &metadata.resolution) {
            collector.visit_entry(key, &metadata.resolution, verifiers, replaced);
        }
    }
    collector.finish()
}

/// Run every active verifier against every candidate with a
/// concurrency cap. Each candidate stops at the first verifier that
/// rejects it.
///
/// `on_entry_checked` is called once per candidate as its check
/// completes, and no more once a transport failure aborts the pass.
#[cfg_attr(not(test), expect(dead_code, reason = "exercised directly by reporting unit tests"))]
pub(super) async fn run_fan_out(
    candidates: Vec<Candidate<'_>>,
    verifiers: &[Arc<dyn ResolutionVerifier>],
    concurrency: Option<usize>,
    on_entry_checked: &mut (dyn FnMut() + Send),
) -> Result<Vec<ResolutionPolicyViolation>, String> {
    let mut matched = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        let ctx = VerifyCtx {
            name: candidate.name,
            version: &candidate.version,
            registry_name: candidate.registry_name,
        };
        match matching_verifiers(candidate.resolution, ctx, verifiers) {
            Some(entry_verifiers) => {
                matched.push(MatchedCandidate { candidate, verifiers: entry_verifiers });
            }
            None => on_entry_checked(),
        }
    }
    run_fan_out_matched(matched, concurrency, on_entry_checked).await
}

/// Run pre-matched verifiers against each candidate with a concurrency cap.
pub(super) async fn run_fan_out_matched(
    matched: Vec<MatchedCandidate<'_>>,
    concurrency: Option<usize>,
    on_entry_checked: &mut (dyn FnMut() + Send),
) -> Result<Vec<ResolutionPolicyViolation>, String> {
    if matched.is_empty() {
        return Ok(Vec::new());
    }
    let limit = concurrency.unwrap_or(DEFAULT_CONCURRENCY).max(1);
    let semaphore = Arc::new(Semaphore::new(limit));
    let futures = FuturesUnordered::new();
    for entry in matched {
        let semaphore = Arc::clone(&semaphore);
        futures.push(async move {
            let _permit = semaphore.acquire().await.expect("semaphore not closed during fan-out");
            evaluate_candidate(entry.candidate, entry.verifiers.as_slice()).await
        });
    }
    drain_fan_out(futures, on_entry_checked).await
}

/// Drain the whole fan-out so no in-flight task is dropped mid-await,
/// keeping only the first abort.
async fn drain_fan_out(
    mut futures: FuturesUnordered<
        impl Future<Output = Result<Option<ResolutionPolicyViolation>, String>>,
    >,
    on_entry_checked: &mut (dyn FnMut() + Send),
) -> Result<Vec<ResolutionPolicyViolation>, String> {
    let mut violations = Vec::new();
    let mut fetch_error: Option<String> = None;
    while let Some(result) = futures.next().await {
        match result {
            Ok(Some(violation)) => violations.push(violation),
            Ok(None) => {}
            Err(message) => {
                if fetch_error.is_none() {
                    fetch_error = Some(message);
                }
            }
        }
        if fetch_error.is_none() {
            on_entry_checked();
        }
    }
    match fetch_error {
        Some(message) => Err(message),
        None => Ok(violations),
    }
}

/// Outcome of evaluating one candidate against the active verifiers.
/// `Err(message)` is a transport failure (the registry couldn't be
/// reached to verify the entry), the runner aborts the whole pass with
/// it rather than collecting it as a policy violation.
async fn evaluate_candidate(
    candidate: Candidate<'_>,
    verifiers: &[&dyn ResolutionVerifier],
) -> Result<Option<ResolutionPolicyViolation>, String> {
    let ctx = VerifyCtx {
        name: candidate.name,
        version: &candidate.version,
        registry_name: candidate.registry_name,
    };
    for &verifier in verifiers {
        match verifier.verify(candidate.resolution, ctx).await {
            ResolutionVerification::Ok => continue,
            ResolutionVerification::Err { code, reason } => {
                return Ok(Some(ResolutionPolicyViolation {
                    name: candidate.name.clone(),
                    version: candidate.version.into_owned(),
                    resolution: candidate.resolution.clone(),
                    code,
                    reason,
                }));
            }
            ResolutionVerification::FetchFailed { message } => return Err(message),
        }
    }
    Ok(None)
}

/// Sort violations by `name@version` and build the matching
/// [`VerifyError`].
pub(super) fn build_verification_error(
    mut violations: Vec<ResolutionPolicyViolation>,
) -> VerifyError {
    violations.sort_by(|left, right| {
        format!("{}@{}", left.name, left.version).cmp(&format!("{}@{}", right.name, right.version))
    });
    let rendered: Vec<RenderedViolation> = violations
        .into_iter()
        .map(|violation| RenderedViolation {
            name: violation.name.to_string(),
            version: violation.version,
            code: violation.code,
            reason: violation.reason,
        })
        .collect();
    VerifyError::from_rendered(&rendered)
}
