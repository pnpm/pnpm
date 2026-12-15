use super::{
    HookedLockfile,
    InstallWithFreshLockfileError,
    after_all_resolved,
    capture_wanted_lockfile,
    save_wanted_lockfile,
};
use crate::{
    LockfileCheckSink,
    SavedLockfileRecord,
};
use async_trait::async_trait;
use pnpm_hooks::{
    HookContext,
    HookError,
    PnpmfileHooks,
    PreResolutionHookContext,
    PreResolutionHookLogger,
    ReadPackageResult,
    node_runtime::NodeJsHooks,
};
use pnpm_lockfile::{
    Lockfile,
    SymlinkedLockfile,
};
use pretty_assertions::assert_eq;
use serde_json::{
    Value,
    json,
};
use std::sync::{
    Arc,
    Mutex,
    atomic::{
        AtomicUsize,
        Ordering,
    },
};
use tempfile::tempdir;

enum AfterAllResolvedSupport {
    Absent,
    Present,
}

struct SpyAfterAllResolvedHook {
    support: AfterAllResolvedSupport,
    calls: AtomicUsize,
    seen_lockfile: Mutex<Option<Value>>,
}

impl SpyAfterAllResolvedHook {
    fn absent() -> Arc<Self> {
        Arc::new(Self {
            support: AfterAllResolvedSupport::Absent,
            calls: AtomicUsize::new(0),
            seen_lockfile: Mutex::new(None),
        })
    }

    fn present() -> Arc<Self> {
        Arc::new(Self {
            support: AfterAllResolvedSupport::Present,
            calls: AtomicUsize::new(0),
            seen_lockfile: Mutex::new(None),
        })
    }

    fn call_count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl PnpmfileHooks for SpyAfterAllResolvedHook {
    async fn read_package(
        &self,
        pkg: Value,
        _: HookContext,
    ) -> Result<ReadPackageResult, HookError> {
        Ok(Arc::new(pkg))
    }

    async fn after_all_resolved(
        &self,
        mut lockfile: Value,
        _: HookContext,
    ) -> Result<Value, HookError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        *self.seen_lockfile.lock().unwrap() = Some(lockfile.clone());
        lockfile["customKey"] = json!("fromHook");
        Ok(lockfile)
    }

    async fn pre_resolution(
        &self,
        ctx: PreResolutionHookContext,
        _: PreResolutionHookLogger,
    ) -> Result<PreResolutionHookContext, HookError> {
        Ok(ctx)
    }

    async fn filter_log(&self, _: Value, _: HookContext) -> bool {
        true
    }

    async fn has_after_all_resolved(&self) -> Result<bool, HookError> {
        Ok(match self.support {
            AfterAllResolvedSupport::Absent => false,
            AfterAllResolvedSupport::Present => true,
        })
    }
}

fn sample_lockfile() -> Lockfile {
    serde_saphyr::from_str(
        "lockfileVersion: '9.0'\n\
         importers:\n\
         \x20 .:\n\
         \x20\x20\x20 dependencies:\n\
         \x20\x20\x20\x20\x20 pkg:\n\
         \x20\x20\x20\x20\x20\x20\x20 specifier: ^1.0.0\n\
         \x20\x20\x20\x20\x20\x20\x20 version: 1.0.0\n",
    )
    .expect("parse sample lockfile")
}

#[tokio::test]
async fn save_wanted_lockfile_skips_after_all_resolved_when_absent() {
    let dir = tempdir().unwrap();
    let target = dir.path().join("pnpm-lock.yaml");
    let lockfile = sample_lockfile();
    let spy = SpyAfterAllResolvedHook::absent();
    let hook: Arc<dyn PnpmfileHooks> = Arc::clone(&spy) as Arc<dyn PnpmfileHooks>;

    let record =
        save_wanted_lockfile(&lockfile, &target, SymlinkedLockfile::Refuse, Some(&hook), None)
            .await
            .expect("save lockfile without afterAllResolved");

    assert_eq!(spy.call_count(), 0);
    dbg!(&record);
    assert!(matches!(record, SavedLockfileRecord::AtPath { .. }));
    let written = std::fs::read_to_string(&target).unwrap();
    eprintln!("WRITTEN:\n{written}");
    assert_eq!(written, lockfile.to_yaml_string().unwrap());
}

#[tokio::test]
async fn capture_wanted_lockfile_skips_after_all_resolved_when_absent() {
    let dir = tempdir().unwrap();
    let target = dir.path().join("pnpm-lock.yaml");
    let lockfile = sample_lockfile();
    let spy = SpyAfterAllResolvedHook::absent();
    let hook: Arc<dyn PnpmfileHooks> = Arc::clone(&spy) as Arc<dyn PnpmfileHooks>;
    let sink: LockfileCheckSink = Arc::new(Mutex::new(None));

    capture_wanted_lockfile(&lockfile, &target, (Some(&hook), None), &sink)
        .await
        .expect("capture lockfile without afterAllResolved");

    assert_eq!(spy.call_count(), 0);
    let captured = sink
        .lock()
        .unwrap()
        .clone()
        .expect("sink populated");
    eprintln!("CAPTURED:\n{captured}");
    assert_eq!(captured, lockfile.to_yaml_string().unwrap());
}

#[tokio::test]
async fn save_wanted_lockfile_skips_after_all_resolved_for_read_package_only_pnpmfile() {
    let dir = tempdir().unwrap();
    let pnpmfile = dir.path().join(".pnpmfile.cjs");
    std::fs::write(&pnpmfile, "module.exports = { hooks: { readPackage (pkg) { return pkg; } } };")
        .unwrap();
    let target = dir.path().join("pnpm-lock.yaml");
    let lockfile = sample_lockfile();
    let hook: Arc<dyn PnpmfileHooks> = Arc::new(NodeJsHooks::new(pnpmfile));

    let hooked =
        after_all_resolved(&lockfile, Some(&hook), None).await.expect("check after_all_resolved");
    assert!(matches!(hooked, HookedLockfile::Unchanged(_)));

    let record =
        save_wanted_lockfile(&lockfile, &target, SymlinkedLockfile::Refuse, Some(&hook), None)
            .await
            .expect("save lockfile with readPackage-only pnpmfile");

    dbg!(&record);
    assert!(matches!(record, SavedLockfileRecord::AtPath { .. }));
    let written = std::fs::read_to_string(&target).unwrap();
    eprintln!("WRITTEN:\n{written}");
    assert_eq!(written, lockfile.to_yaml_string().unwrap());
}

#[tokio::test]
async fn save_and_capture_wanted_lockfile_invoke_after_all_resolved_when_present() {
    let dir = tempdir().unwrap();
    let target = dir.path().join("pnpm-lock.yaml");
    let lockfile = sample_lockfile();
    let spy = SpyAfterAllResolvedHook::present();
    let hook: Arc<dyn PnpmfileHooks> = Arc::clone(&spy) as Arc<dyn PnpmfileHooks>;

    let record =
        save_wanted_lockfile(&lockfile, &target, SymlinkedLockfile::Refuse, Some(&hook), None)
            .await
            .expect("save lockfile with afterAllResolved");

    assert_eq!(spy.call_count(), 1);
    assert_eq!(record, SavedLockfileRecord::Unrecordable);
    let seen = spy.seen_lockfile
        .lock()
        .unwrap()
        .clone()
        .expect("hook received lockfile value");
    assert_eq!(seen["lockfileVersion"], json!("9.0"));
    assert_eq!(seen["importers"]["."]["dependencies"]["pkg"]["version"], json!("1.0.0"));

    let written = std::fs::read_to_string(&target).unwrap();
    eprintln!("WRITTEN:\n{written}");
    assert!(written.contains("customKey: fromHook"));
    assert!(written.contains("pkg:"));

    let sink: LockfileCheckSink = Arc::new(Mutex::new(None));
    capture_wanted_lockfile(&lockfile, &target, (Some(&hook), None), &sink)
        .await
        .expect("capture lockfile with afterAllResolved");

    assert_eq!(spy.call_count(), 2);
    let captured = sink
        .lock()
        .unwrap()
        .clone()
        .expect("sink populated");
    eprintln!("CAPTURED:\n{captured}");
    assert!(captured.contains("customKey: fromHook"));
    assert!(captured.contains("pkg:"));
}

#[tokio::test]
async fn save_wanted_lockfile_surfaces_failing_pnpmfile_from_capability_check() {
    let dir = tempdir().unwrap();
    let pnpmfile = dir.path().join(".pnpmfile.cjs");
    std::fs::write(&pnpmfile, "throw new Error('broken pnpmfile');").unwrap();
    let target = dir.path().join("pnpm-lock.yaml");
    let lockfile = sample_lockfile();
    let hook: Arc<dyn PnpmfileHooks> = Arc::new(NodeJsHooks::new(pnpmfile));

    let err =
        save_wanted_lockfile(&lockfile, &target, SymlinkedLockfile::Refuse, Some(&hook), None)
            .await
            .expect_err("broken pnpmfile must fail");

    eprintln!("ERROR:\n{err}");
    assert!(matches!(err, InstallWithFreshLockfileError::AfterAllResolvedHook(_)));
}

#[tokio::test]
async fn save_and_capture_preserve_after_all_resolved_getter_errors() {
    let dir = tempdir().unwrap();
    let pnpmfile = dir.path().join(".pnpmfile.cjs");
    std::fs::write(
        &pnpmfile,
        "module.exports = { hooks: { get afterAllResolved() { throw new Error('broken getter'); } } };",
    )
    .unwrap();
    let target = dir.path().join("pnpm-lock.yaml");
    let lockfile = sample_lockfile();
    let hook: Arc<dyn PnpmfileHooks> = Arc::new(NodeJsHooks::new(pnpmfile));

    let save_err =
        save_wanted_lockfile(&lockfile, &target, SymlinkedLockfile::Refuse, Some(&hook), None)
            .await
            .expect_err("throwing getter must fail save");
    let save_message = save_err.to_string();
    eprintln!("SAVE ERROR:\n{save_message}");
    assert!(matches!(save_err, InstallWithFreshLockfileError::AfterAllResolvedHook(_)));
    assert!(save_message.contains("broken getter"));

    let sink: LockfileCheckSink = Arc::new(Mutex::new(None));
    let capture_err = capture_wanted_lockfile(&lockfile, &target, (Some(&hook), None), &sink)
        .await
        .expect_err("throwing getter must fail capture");
    let capture_message = capture_err.to_string();
    eprintln!("CAPTURE ERROR:\n{capture_message}");
    assert!(matches!(capture_err, InstallWithFreshLockfileError::AfterAllResolvedHook(_)));
    assert!(capture_message.contains("broken getter"));
}
