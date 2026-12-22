use std::sync::{
    Arc,
    Mutex,
    atomic::{
        AtomicUsize,
        Ordering,
    },
};

use pnpm_lockfile::LockfileResolution;
use pnpm_reporter::{
    LockfileVerificationMessage,
    LogEvent,
    Reporter,
    SilentReporter,
};
use pnpm_resolving_resolver_base::{
    ResolutionVerification,
    ResolutionVerifier,
    VerifyCtx,
    VerifyFuture,
};
use tempfile::TempDir;

use super::{
    super::{
        ReplacedCandidate,
        ReplacedEntries,
        VerifyLockfileResolutionsOptions,
        candidates::collect_matching_candidates,
        collect_resolution_policy_violations,
        verify_lockfile_resolutions,
    },
    TWO_PKG_LOCKFILE,
    parse,
};
use crate::VerifyError;

struct PredicateVerifier {
    predicate: fn(&LockfileResolution, VerifyCtx<'_>) -> bool,
    reject_name: Option<&'static str>,
    code: &'static str,
    calls: Arc<AtomicUsize>,
    panic_on_verify: bool,
    policy: serde_json::Map<String, serde_json::Value>,
}

impl PredicateVerifier {
    fn new(predicate: fn(&LockfileResolution, VerifyCtx<'_>) -> bool) -> Self {
        Self {
            predicate,
            reject_name: None,
            code: "POLICY_VIOLATION",
            calls: Arc::new(AtomicUsize::new(0)),
            panic_on_verify: false,
            policy: serde_json::Map::new(),
        }
    }

    fn rejecting(mut self, name: &'static str, code: &'static str) -> Self {
        self.reject_name = Some(name);
        self.code = code;
        self
    }

    fn panicking(mut self) -> Self {
        self.panic_on_verify = true;
        self
    }
}

impl ResolutionVerifier for PredicateVerifier {
    fn might_verify(&self, resolution: &LockfileResolution, ctx: VerifyCtx<'_>) -> bool {
        (self.predicate)(resolution, ctx)
    }

    fn verify<'a>(
        &'a self,
        _resolution: &'a LockfileResolution,
        ctx: VerifyCtx<'a>,
    ) -> VerifyFuture<'a> {
        assert!(!self.panic_on_verify, "verify must not be called when might_verify is false");
        self.calls.fetch_add(1, Ordering::SeqCst);
        let matches = self.reject_name.is_some_and(|target| ctx.name.to_string() == target);
        let code = self.code;
        Box::pin(async move {
            if matches {
                ResolutionVerification::Err { code, reason: "rejected in test".to_string() }
            } else {
                ResolutionVerification::Ok
            }
        })
    }

    fn policy(&self) -> &serde_json::Map<String, serde_json::Value> {
        &self.policy
    }

    fn can_trust_past_check(&self, _cached: &serde_json::Map<String, serde_json::Value>) -> bool {
        true
    }
}

fn match_all(_resolution: &LockfileResolution, _ctx: VerifyCtx<'_>) -> bool {
    true
}

fn match_none(_resolution: &LockfileResolution, _ctx: VerifyCtx<'_>) -> bool {
    false
}

fn match_acme_or_tarball(resolution: &LockfileResolution, ctx: VerifyCtx<'_>) -> bool {
    ctx.name.to_string() == "acme" || matches!(resolution, LockfileResolution::Tarball(_))
}

fn match_tarball_only(resolution: &LockfileResolution, _ctx: VerifyCtx<'_>) -> bool {
    matches!(resolution, LockfileResolution::Tarball(_))
}

#[test]
fn collect_candidates_dedupes_identical_resolutions_and_preserves_distinct_ones() {
    let lockfile = parse(
        "lockfileVersion: '9.0'

packages:

  react@17.0.2(peer@1.0.0):
    resolution: {integrity: sha512-TIE61hcgbI/SlJh/0c1sT1SZbBlpg7WiZcs65WPJhoIZQPhH1SCpcGA7LgrVXT15lwN3HV4GQM/MJ9aKEn3Qfg==}

  react@17.0.2(peer@2.0.0):
    resolution: {integrity: sha512-TIE61hcgbI/SlJh/0c1sT1SZbBlpg7WiZcs65WPJhoIZQPhH1SCpcGA7LgrVXT15lwN3HV4GQM/MJ9aKEn3Qfg==}

  react@17.0.2(peer@3.0.0):
    resolution: {integrity: sha512-s4h96KtLDUQlsENhMn1ar8t2bEa+q/YAtj8pPPdIjPDGBDIVNsrD9aXNWqspUe6AzKCIG0C1HZZLqLV7qpOBGA==}

  '@corp/acme@1.0.0':
    resolution: {integrity: sha512-TIE61hcgbI/SlJh/0c1sT1SZbBlpg7WiZcs65WPJhoIZQPhH1SCpcGA7LgrVXT15lwN3HV4GQM/MJ9aKEn3Qfg==}

  '@corp/acme@legacy:1.0.0':
    resolution: {integrity: sha512-s4h96KtLDUQlsENhMn1ar8t2bEa+q/YAtj8pPPdIjPDGBDIVNsrD9aXNWqspUe6AzKCIG0C1HZZLqLV7qpOBGA==}

  local-pkg@file:packages/local:
    resolution: {type: directory, directory: packages/local}

  git-pkg@git+https://example.com/repo.git#0123456789abcdef0123456789abcdef01234567:
    resolution: {type: git, repo: https://example.com/repo.git, commit: 0123456789abcdef0123456789abcdef01234567}

  build-pkg@1.0.0+build.1(peer@1.0.0):
    resolution: {integrity: sha512-TIE61hcgbI/SlJh/0c1sT1SZbBlpg7WiZcs65WPJhoIZQPhH1SCpcGA7LgrVXT15lwN3HV4GQM/MJ9aKEn3Qfg==}

  build-pkg@1.0.0+build.2(peer@2.0.0):
    resolution: {integrity: sha512-TIE61hcgbI/SlJh/0c1sT1SZbBlpg7WiZcs65WPJhoIZQPhH1SCpcGA7LgrVXT15lwN3HV4GQM/MJ9aKEn3Qfg==}
",
    );

    let always_match =
        Arc::new(PredicateVerifier::new(match_all).panicking()) as Arc<dyn ResolutionVerifier>;
    let selection =
        collect_matching_candidates(&lockfile, std::slice::from_ref(&always_match), None);
    assert_eq!(selection.unmatched_entries, 0);
    assert!(!selection.skipped_replaced);
    let candidates: Vec<_> = selection.matched
        .iter()
        .map(|entry| &entry.candidate)
        .collect();
    assert_eq!(candidates.len(), 8);

    let build_versions: Vec<&str> = candidates
        .iter()
        .filter(|candidate| candidate.name.to_string() == "build-pkg")
        .map(|candidate| candidate.version.as_ref())
        .collect();
    assert_eq!(build_versions.len(), 2, "expected 2 build-pkg variants, got: {build_versions:?}");
    assert!(
        build_versions.contains(&"1.0.0+build.1"),
        "missing 1.0.0+build.1 in: {build_versions:?}",
    );
    assert!(
        build_versions.contains(&"1.0.0+build.2"),
        "missing 1.0.0+build.2 in: {build_versions:?}",
    );

    let react_count = candidates
        .iter()
        .filter(|candidate| candidate.name.to_string() == "react")
        .count();
    assert_eq!(react_count, 2);

    let qualified = candidates
        .iter()
        .find(|candidate| candidate.registry_name == Some("legacy"))
        .expect("registry-qualified candidate present");
    assert_eq!(qualified.name.to_string(), "@corp/acme");
    assert_eq!(qualified.version, "1.0.0");

    let local = candidates
        .iter()
        .find(|candidate| candidate.name.to_string() == "local-pkg")
        .expect("local candidate present");
    assert_eq!(local.version, "file:packages/local");

    let git = candidates
        .iter()
        .find(|candidate| candidate.name.to_string() == "git-pkg")
        .expect("git candidate present");
    assert_eq!(
        git.version,
        "git+https://example.com/repo.git#0123456789abcdef0123456789abcdef01234567",
    );
}

#[tokio::test]
async fn skips_candidate_construction_and_preserves_progress_when_no_verifier_applies() {
    static EVENTS: Mutex<Vec<LogEvent>> = Mutex::new(Vec::new());
    EVENTS.lock().unwrap().clear();
    struct RecordingReporter;
    impl Reporter for RecordingReporter {
        fn emit(event: &LogEvent) {
            EVENTS
                .lock()
                .unwrap()
                .push(event.clone());
        }
    }

    let lockfile = parse(
        "lockfileVersion: '9.0'

importers:

  .:
    dependencies:
      acme:
        specifier: ^1.0.0
        version: 1.0.0(peer@1.0.0)
      acme-two:
        specifier: npm:acme@^1.0.0
        version: acme@1.0.0(peer@2.0.0)
      bravo:
        specifier: ^2.0.0
        version: 2.0.0

packages:

  acme@1.0.0(peer@1.0.0):
    resolution: {integrity: sha512-TIE61hcgbI/SlJh/0c1sT1SZbBlpg7WiZcs65WPJhoIZQPhH1SCpcGA7LgrVXT15lwN3HV4GQM/MJ9aKEn3Qfg==}

  acme@1.0.0(peer@2.0.0):
    resolution: {integrity: sha512-TIE61hcgbI/SlJh/0c1sT1SZbBlpg7WiZcs65WPJhoIZQPhH1SCpcGA7LgrVXT15lwN3HV4GQM/MJ9aKEn3Qfg==}

  bravo@2.0.0:
    resolution: {integrity: sha512-s4h96KtLDUQlsENhMn1ar8t2bEa+q/YAtj8pPPdIjPDGBDIVNsrD9aXNWqspUe6AzKCIG0C1HZZLqLV7qpOBGA==}

snapshots:

  acme@1.0.0(peer@1.0.0): {}
  acme@1.0.0(peer@2.0.0): {}
  bravo@2.0.0: {}
",
    );

    let verifier =
        Arc::new(PredicateVerifier::new(match_none).panicking()) as Arc<dyn ResolutionVerifier>;
    let selection = collect_matching_candidates(&lockfile, std::slice::from_ref(&verifier), None);
    assert!(
        selection.matched.is_empty(),
        "expected no matched candidates, got: {}",
        selection.matched.len(),
    );
    assert_eq!(selection.unmatched_entries, 2);
    assert!(!selection.skipped_replaced);

    verify_lockfile_resolutions::<RecordingReporter>(
        &lockfile,
        std::slice::from_ref(&verifier),
        &VerifyLockfileResolutionsOptions::default(),
    )
    .await
    .expect("unmatched lockfile must verify cleanly");

    let violations =
        collect_resolution_policy_violations(&lockfile, std::slice::from_ref(&verifier), None)
            .await
            .expect("collect mode succeeds");
    assert!(violations.is_empty());

    let captured = EVENTS.lock().unwrap();
    assert_eq!(captured.len(), 2, "expected Started + Done, got: {captured:?}");
    let LogEvent::LockfileVerification(start_log) = &captured[0] else {
        panic!("expected Started log event, got: {:?}", captured[0]);
    };
    assert!(
        matches!(start_log.message, LockfileVerificationMessage::Started { entries: 2, .. }),
        "expected Started(2), got: {:?}",
        start_log.message,
    );
    let LogEvent::LockfileVerification(done_log) = &captured[1] else {
        panic!("expected Done log event, got: {:?}", captured[1]);
    };
    assert!(
        matches!(
            done_log.message,
            LockfileVerificationMessage::Done { entries: 2, checked: 2, .. }
        ),
        "expected Done(2, 2), got: {:?}",
        done_log.message,
    );
}

#[tokio::test]
async fn mixed_active_and_inactive_verifiers_filter_candidates_and_report_full_counts() {
    static EVENTS: Mutex<Vec<LogEvent>> = Mutex::new(Vec::new());
    EVENTS.lock().unwrap().clear();
    struct RecordingReporter;
    impl Reporter for RecordingReporter {
        fn emit(event: &LogEvent) {
            EVENTS
                .lock()
                .unwrap()
                .push(event.clone());
        }
    }

    let lockfile = parse(
        "lockfileVersion: '9.0'

importers:

  .:
    dependencies:
      acme:
        specifier: ^1.0.0
        version: 1.0.0
      bravo:
        specifier: ^2.0.0
        version: 2.0.0
      charlie:
        specifier: ^3.0.0
        version: 3.0.0

packages:

  acme@1.0.0:
    resolution: {integrity: sha512-TIE61hcgbI/SlJh/0c1sT1SZbBlpg7WiZcs65WPJhoIZQPhH1SCpcGA7LgrVXT15lwN3HV4GQM/MJ9aKEn3Qfg==}

  bravo@2.0.0:
    resolution: {integrity: sha512-s4h96KtLDUQlsENhMn1ar8t2bEa+q/YAtj8pPPdIjPDGBDIVNsrD9aXNWqspUe6AzKCIG0C1HZZLqLV7qpOBGA==}

  charlie@3.0.0:
    resolution: {tarball: https://registry.npmjs.org/charlie/-/charlie-3.0.0.tgz, integrity: sha512-s4h96KtLDUQlsENhMn1ar8t2bEa+q/YAtj8pPPdIjPDGBDIVNsrD9aXNWqspUe6AzKCIG0C1HZZLqLV7qpOBGA==}

snapshots:

  acme@1.0.0: {}
  bravo@2.0.0: {}
  charlie@3.0.0: {}
",
    );

    let first = Arc::new(
        PredicateVerifier::new(match_acme_or_tarball).rejecting("charlie", "TARBALL_URL_MISMATCH"),
    );
    let second = Arc::new(PredicateVerifier::new(match_tarball_only));
    let third = Arc::new(PredicateVerifier::new(match_none).panicking());

    let verifiers: Vec<Arc<dyn ResolutionVerifier>> = vec![
        Arc::clone(&first) as Arc<dyn ResolutionVerifier>,
        Arc::clone(&second) as Arc<dyn ResolutionVerifier>,
        Arc::clone(&third) as Arc<dyn ResolutionVerifier>,
    ];

    let selection = collect_matching_candidates(&lockfile, &verifiers, None);
    assert_eq!(selection.unmatched_entries, 1);
    assert_eq!(selection.matched.len(), 2);

    let err = verify_lockfile_resolutions::<RecordingReporter>(
        &lockfile,
        &verifiers,
        &VerifyLockfileResolutionsOptions::default(),
    )
    .await
    .expect_err("charlie rejection must fail verification");
    let VerifyError::TarballUrlMismatch { count, breakdown } = err else {
        panic!("expected TarballUrlMismatch, got: {err:?}");
    };
    assert_eq!(count, 1);
    assert!(breakdown.contains("charlie@3.0.0"), "breakdown: {breakdown}");
    assert_eq!(first.calls.load(Ordering::SeqCst), 2);
    assert_eq!(second.calls.load(Ordering::SeqCst), 0);

    let captured = EVENTS.lock().unwrap();
    assert!(
        captured.len() >= 2,
        "expected Started + optional Progress + Failed, got: {captured:?}",
    );
    let Some(LogEvent::LockfileVerification(start_log)) = captured.first() else {
        panic!("expected Started log event first, got: {:?}", captured.first());
    };
    assert!(
        matches!(start_log.message, LockfileVerificationMessage::Started { entries: 3, .. }),
        "expected Started(3), got: {:?}",
        start_log.message,
    );
    for middle in &captured[1..captured.len() - 1] {
        let LogEvent::LockfileVerification(progress_log) = middle else {
            panic!("expected intermediate Progress log event, got: {middle:?}");
        };
        assert!(
            matches!(progress_log.message, LockfileVerificationMessage::Progress { .. }),
            "expected Progress between Started and Failed, got: {:?}",
            progress_log.message,
        );
    }
    let Some(LogEvent::LockfileVerification(failed_log)) = captured.last() else {
        panic!("expected Failed log event last, got: {:?}", captured.last());
    };
    assert!(
        matches!(
            failed_log.message,
            LockfileVerificationMessage::Failed { entries: 3, checked: 3, .. }
        ),
        "expected Failed(3, 3), got: {:?}",
        failed_log.message,
    );
}

#[tokio::test]
async fn replaced_entries_track_skip_across_matched_and_unmatched_candidates() {
    fn is_bravo(candidate: ReplacedCandidate<'_>) -> bool {
        candidate.name.to_string() == "bravo"
    }

    let lockfile = parse(TWO_PKG_LOCKFILE);
    let verifier = Arc::new(
        PredicateVerifier::new(match_tarball_or_bravo).rejecting("bravo", "TRUST_DOWNGRADE"),
    ) as Arc<dyn ResolutionVerifier>;

    let selection = collect_matching_candidates(
        &lockfile,
        std::slice::from_ref(&verifier),
        Some(ReplacedEntries(&is_bravo)),
    );
    assert!(
        selection.matched.is_empty(),
        "expected no matched candidates after replacing bravo, got: {}",
        selection.matched.len(),
    );
    assert_eq!(selection.unmatched_entries, 1);
    assert!(selection.skipped_replaced);

    let dir = TempDir::new().expect("tempdir");
    let lockfile_path = dir.path().join("pnpm-lock.yaml");
    std::fs::write(&lockfile_path, TWO_PKG_LOCKFILE).expect("write lockfile");
    let cache_dir = dir.path().join("cache");

    verify_lockfile_resolutions::<SilentReporter>(
        &lockfile,
        std::slice::from_ref(&verifier),
        &VerifyLockfileResolutionsOptions {
            lockfile_path: Some(&lockfile_path),
            cache_dir: Some(&cache_dir),
            replaced: Some(ReplacedEntries(&is_bravo)),
            ..Default::default()
        },
    )
    .await
    .expect("replaced bravo must be skipped");

    assert!(!cache_dir.join(crate::CACHE_FILE_NAME).exists());

    let empty_selection =
        collect_matching_candidates(&lockfile, &[], Some(ReplacedEntries(&is_bravo)));
    assert!(
        empty_selection.matched.is_empty(),
        "expected no matched candidates with no verifiers, got: {}",
        empty_selection.matched.len(),
    );
    assert_eq!(empty_selection.unmatched_entries, 1);
    assert!(empty_selection.skipped_replaced);
}

#[test]
fn dedupes_many_distinct_resolutions_under_same_name_and_version_without_quadratic_scan() {
    use std::fmt::Write as _;

    let mut raw = String::from("lockfileVersion: '9.0'\n\npackages:\n\n");
    for idx in 0..1_200 {
        let _ = writeln!(
            raw,
            "  shared@1.0.0(peer@{idx}.0.0):\n    resolution: {{tarball: https://registry.example.com/shared-{variant}.tgz, integrity: sha512-TIE61hcgbI/SlJh/0c1sT1SZbBlpg7WiZcs65WPJhoIZQPhH1SCpcGA7LgrVXT15lwN3HV4GQM/MJ9aKEn3Qfg==}}",
            variant = idx % 800,
        );
    }
    let lockfile = parse(&raw);
    let always_match =
        Arc::new(PredicateVerifier::new(match_all).panicking()) as Arc<dyn ResolutionVerifier>;
    let selection =
        collect_matching_candidates(&lockfile, std::slice::from_ref(&always_match), None);
    assert_eq!(selection.unmatched_entries, 0);
    assert_eq!(selection.matched.len(), 800);
}

fn match_tarball_or_bravo(resolution: &LockfileResolution, ctx: VerifyCtx<'_>) -> bool {
    ctx.name.to_string() == "bravo" || matches!(resolution, LockfileResolution::Tarball(_))
}
