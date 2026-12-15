use super::{
    CombinedPnpmfileHooks,
    HookContext,
    HookError,
    PnpmfileHooks,
    PreResolutionHookContext,
    PreResolutionHookLogger,
    ReadPackageResult,
};
use async_trait::async_trait;
use serde_json::{
    Value,
    json,
};
use std::sync::{
    Arc,
    atomic::{
        AtomicUsize,
        Ordering,
    },
};

enum AfterAllResolvedBehavior {
    Absent,
    Present,
    Failing(&'static str),
}

struct SpyMemberHooks {
    behavior: AfterAllResolvedBehavior,
    after_all_resolved_calls: AtomicUsize,
}

impl SpyMemberHooks {
    fn absent() -> Arc<Self> {
        Arc::new(Self {
            behavior: AfterAllResolvedBehavior::Absent,
            after_all_resolved_calls: AtomicUsize::new(0),
        })
    }

    fn present() -> Arc<Self> {
        Arc::new(Self {
            behavior: AfterAllResolvedBehavior::Present,
            after_all_resolved_calls: AtomicUsize::new(0),
        })
    }

    fn failing(message: &'static str) -> Arc<Self> {
        Arc::new(Self {
            behavior: AfterAllResolvedBehavior::Failing(message),
            after_all_resolved_calls: AtomicUsize::new(0),
        })
    }

    fn call_count(&self) -> usize {
        self.after_all_resolved_calls.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl PnpmfileHooks for SpyMemberHooks {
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
        self.after_all_resolved_calls.fetch_add(1, Ordering::SeqCst);
        match self.behavior {
            AfterAllResolvedBehavior::Absent => {
                panic!("after_all_resolved must not be called when absent")
            }
            AfterAllResolvedBehavior::Present => {
                lockfile["fromSpy"] = json!(true);
                Ok(lockfile)
            }
            AfterAllResolvedBehavior::Failing(message) => Err(HookError::Execution {
                pnpmfile: "spy.cjs".to_string(),
                message: message.to_string(),
            }),
        }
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
        match self.behavior {
            AfterAllResolvedBehavior::Absent => Ok(false),
            AfterAllResolvedBehavior::Present => Ok(true),
            AfterAllResolvedBehavior::Failing(message) => Err(HookError::Execution {
                pnpmfile: "spy.cjs".to_string(),
                message: message.to_string(),
            }),
        }
    }
}

#[tokio::test]
async fn combined_after_all_resolved_skips_absent_members_without_dispatching() {
    let absent = SpyMemberHooks::absent();
    let present = SpyMemberHooks::present();
    let combined = CombinedPnpmfileHooks {
        hooks: vec![
            Arc::clone(&absent) as Arc<dyn PnpmfileHooks>,
            Arc::clone(&present) as Arc<dyn PnpmfileHooks>,
        ],
        checksum_skips: 0,
        workspace_hooks_from: 2,
    };

    let ctx = HookContext { log: Arc::new(|_| {}), dir: None };
    let result = combined
        .after_all_resolved(json!({ "lockfileVersion": "9.0" }), ctx)
        .await
        .expect("run combined after_all_resolved");

    assert_eq!(absent.call_count(), 0);
    assert_eq!(present.call_count(), 1);
    assert_eq!(result["fromSpy"], json!(true));
}

#[tokio::test]
async fn combined_after_all_resolved_surfaces_member_capability_error() {
    let present = SpyMemberHooks::present();
    let failing = SpyMemberHooks::failing("broken capability getter");
    let combined = CombinedPnpmfileHooks {
        hooks: vec![
            Arc::clone(&present) as Arc<dyn PnpmfileHooks>,
            Arc::clone(&failing) as Arc<dyn PnpmfileHooks>,
        ],
        checksum_skips: 0,
        workspace_hooks_from: 2,
    };

    let ctx = HookContext { log: Arc::new(|_| {}), dir: None };
    let err = combined
        .after_all_resolved(json!({ "lockfileVersion": "9.0" }), ctx)
        .await
        .expect_err("failing capability check must fail combined dispatch");

    let message = err.to_string();
    eprintln!("ERROR:\n{message}");
    assert!(message.contains("broken capability getter"));
    assert_eq!(present.call_count(), 1);
    assert_eq!(failing.call_count(), 0);
}
