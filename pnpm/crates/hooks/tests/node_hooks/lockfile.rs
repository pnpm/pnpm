use super::write_custom_resolvers_pnpmfile;
use pnpm_hooks::PnpmfileHooks as _;
use std::sync::{
    Arc,
    Mutex,
};
use tempfile::TempDir;

#[tokio::test]
async fn test_node_js_hooks_pre_resolution() {
    let tmp = TempDir::new().expect("temp dir");
    let pnpmfile_path = tmp.path().join(".pnpmfile.cjs");
    std::fs::write(
        &pnpmfile_path,
        r"
module.exports = {
  hooks: { preResolution }
}

function preResolution(ctx, logger) {
  // Verify both ctx and logger are passed correctly
  if (ctx.lockfileDir !== '/test/lockfile') throw new Error('wrong lockfileDir');
  if (ctx.storeDir !== '/test/store') throw new Error('wrong storeDir');
  if (typeof logger.info !== 'function') throw new Error('missing logger.info');
  if (typeof logger.warn !== 'function') throw new Error('missing logger.warn');
}
",
    )
    .expect("write pnpmfile");

    let hooks = pnpm_hooks::node_runtime::NodeJsHooks::new(pnpmfile_path);

    let ctx = pnpm_hooks::PreResolutionHookContext {
        wanted_lockfile: serde_json::json!({}),
        current_lockfile: serde_json::json!({}),
        exists_current_lockfile: false,
        exists_non_empty_wanted_lockfile: false,
        lockfile_dir: "/test/lockfile".to_string(),
        store_dir: "/test/store".to_string(),
        registries: serde_json::json!({ "default": "http://localhost:1234/" }),
    };

    hooks
        .pre_resolution(
            ctx,
            pnpm_hooks::PreResolutionHookLogger { info: Arc::new(|_| {}), warn: Arc::new(|_| {}) },
        )
        .await
        .expect("run preResolution");
}

#[tokio::test]
async fn test_node_js_hooks_pre_resolution_mjs() {
    let tmp = TempDir::new().expect("temp dir");
    let hooks_dir = tmp.path().join("hooks #100%");
    std::fs::create_dir(&hooks_dir).expect("create hooks dir");
    let pnpmfile_path = hooks_dir.join(".pnpmfile.mjs");
    std::fs::write(
        &pnpmfile_path,
        r"
export const hooks = { preResolution };

function preResolution(ctx, logger) {
  // Verify both ctx and logger are passed correctly
  if (ctx.lockfileDir !== '/test/lockfile') throw new Error('wrong lockfileDir');
  if (ctx.storeDir !== '/test/store') throw new Error('wrong storeDir');
  if (typeof logger.info !== 'function') throw new Error('missing logger.info');
  if (typeof logger.warn !== 'function') throw new Error('missing logger.warn');
  logger.info('preResolution loaded');
}
",
    )
    .expect("write pnpmfile");

    let hooks = pnpm_hooks::node_runtime::NodeJsHooks::new(pnpmfile_path);

    let ctx = pnpm_hooks::PreResolutionHookContext {
        wanted_lockfile: serde_json::json!({}),
        current_lockfile: serde_json::json!({}),
        exists_current_lockfile: false,
        exists_non_empty_wanted_lockfile: false,
        lockfile_dir: "/test/lockfile".to_string(),
        store_dir: "/test/store".to_string(),
        registries: serde_json::json!({ "default": "http://localhost:1234/" }),
    };

    let info_messages = Arc::new(Mutex::new(Vec::new()));
    let captured_info_messages = Arc::clone(&info_messages);
    hooks
        .pre_resolution(
            ctx,
            pnpm_hooks::PreResolutionHookLogger {
                info: Arc::new(move |message| {
                    captured_info_messages
                        .lock()
                        .unwrap()
                        .push(message);
                }),
                warn: Arc::new(|_| {}),
            },
        )
        .await
        .expect("run preResolution");

    let info_messages = info_messages.lock().unwrap();
    dbg!(&*info_messages);
    assert_eq!(info_messages.as_slice(), ["preResolution loaded"]);
}

#[tokio::test]
async fn empty_mjs_is_a_noop_for_pre_resolution() {
    let tmp = TempDir::new().expect("temp dir");
    let pnpmfile_path = tmp.path().join(".pnpmfile.mjs");
    std::fs::write(&pnpmfile_path, "export {};").expect("write pnpmfile");
    let hooks = pnpm_hooks::node_runtime::NodeJsHooks::new(pnpmfile_path);
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let captured_warnings = Arc::clone(&warnings);

    hooks
        .pre_resolution(
            pnpm_hooks::PreResolutionHookContext {
                wanted_lockfile: serde_json::json!({}),
                current_lockfile: serde_json::json!({}),
                exists_current_lockfile: false,
                exists_non_empty_wanted_lockfile: false,
                lockfile_dir: "/test/lockfile".to_string(),
                store_dir: "/test/store".to_string(),
                registries: serde_json::json!({}),
            },
            pnpm_hooks::PreResolutionHookLogger {
                info: Arc::new(|_| {}),
                warn: Arc::new(move |message| {
                    captured_warnings
                        .lock()
                        .unwrap()
                        .push(message);
                }),
            },
        )
        .await
        .expect("run preResolution");

    let warnings = warnings.lock().unwrap();
    dbg!(&*warnings);
    assert!(warnings.is_empty());
}

fn pre_resolution_context() -> pnpm_hooks::PreResolutionHookContext {
    pnpm_hooks::PreResolutionHookContext {
        wanted_lockfile: serde_json::json!({ "lockfileVersion": "9.0", "importers": {} }),
        current_lockfile: serde_json::json!({ "lockfileVersion": "9.0" }),
        exists_current_lockfile: true,
        exists_non_empty_wanted_lockfile: false,
        lockfile_dir: "/test/lockfile".to_string(),
        store_dir: "/test/store".to_string(),
        registries: serde_json::json!({}),
    }
}

fn silent_logger() -> pnpm_hooks::PreResolutionHookLogger {
    pnpm_hooks::PreResolutionHookLogger { info: Arc::new(|_| {}), warn: Arc::new(|_| {}) }
}

#[tokio::test]
async fn pre_resolution_returns_the_lockfiles_as_the_hook_mutated_them() {
    let tmp = TempDir::new().expect("temp dir");
    let pnpmfile_path = tmp.path().join(".pnpmfile.cjs");
    std::fs::write(
        &pnpmfile_path,
        r"
module.exports = { hooks: { async preResolution (ctx) {
  await Promise.resolve();
  ctx.wantedLockfile.overrides = { foo: '1.0.0' };
  ctx.currentLockfile.importers = {};
} } }
",
    )
    .expect("write pnpmfile");

    let hooks = pnpm_hooks::node_runtime::NodeJsHooks::new(pnpmfile_path);
    let ctx = hooks
        .pre_resolution(pre_resolution_context(), silent_logger())
        .await
        .expect("run preResolution");

    assert_eq!(
        ctx.wanted_lockfile,
        serde_json::json!({ "lockfileVersion": "9.0", "importers": {}, "overrides": { "foo": "1.0.0" } }),
    );
    assert_eq!(
        ctx.current_lockfile,
        serde_json::json!({ "lockfileVersion": "9.0", "importers": {} }),
    );
    assert_eq!(ctx.lockfile_dir, "/test/lockfile");
}

#[tokio::test]
async fn pre_resolution_ignores_reassigned_lockfiles_and_the_return_value() {
    let tmp = TempDir::new().expect("temp dir");
    let pnpmfile_path = tmp.path().join(".pnpmfile.cjs");
    std::fs::write(
        &pnpmfile_path,
        r"
module.exports = { hooks: { preResolution (ctx) {
  ctx.wantedLockfile = { lockfileVersion: '9.0', overrides: { foo: '1.0.0' } };
  return { wantedLockfile: {}, currentLockfile: {} };
} } }
",
    )
    .expect("write pnpmfile");

    let hooks = pnpm_hooks::node_runtime::NodeJsHooks::new(pnpmfile_path);
    let ctx = hooks
        .pre_resolution(pre_resolution_context(), silent_logger())
        .await
        .expect("run preResolution");

    let unchanged = pre_resolution_context();
    assert_eq!(ctx.wanted_lockfile, unchanged.wanted_lockfile);
    assert_eq!(ctx.current_lockfile, unchanged.current_lockfile);
}

#[tokio::test]
async fn a_throwing_pre_resolution_hook_fails() {
    let tmp = TempDir::new().expect("temp dir");
    let pnpmfile_path = tmp.path().join(".pnpmfile.cjs");
    std::fs::write(
        &pnpmfile_path,
        "module.exports = { hooks: { preResolution () { throw new Error('rejected lockfile') } } }",
    )
    .expect("write pnpmfile");

    let hooks = pnpm_hooks::node_runtime::NodeJsHooks::new(pnpmfile_path);
    let error = hooks
        .pre_resolution(pre_resolution_context(), silent_logger())
        .await
        .expect_err("a throwing hook fails");
    dbg!(&error);
    assert!(
        matches!(&error, pnpm_hooks::HookError::Execution { message, .. } if message.contains("rejected lockfile")),
    );
}

#[tokio::test]
async fn pre_resolution_logger_and_output_reach_their_levels() {
    let tmp = TempDir::new().expect("temp dir");
    let pnpmfile_path = tmp.path().join(".pnpmfile.cjs");
    std::fs::write(
        &pnpmfile_path,
        r"
module.exports = { hooks: { preResolution (ctx, logger) {
  logger.info('info message');
  logger.warn('warn message');
  console.log('raw output');
} } }
",
    )
    .expect("write pnpmfile");

    let hooks = pnpm_hooks::node_runtime::NodeJsHooks::new(pnpmfile_path);
    let messages = Arc::new(Mutex::new(Vec::new()));
    let info_messages = Arc::clone(&messages);
    let warn_messages = Arc::clone(&messages);
    hooks
        .pre_resolution(
            pre_resolution_context(),
            pnpm_hooks::PreResolutionHookLogger {
                info: Arc::new(move |message| {
                    info_messages
                        .lock()
                        .unwrap()
                        .push(("info", message));
                }),
                warn: Arc::new(move |message| {
                    warn_messages
                        .lock()
                        .unwrap()
                        .push(("warn", message));
                }),
            },
        )
        .await
        .expect("run preResolution");

    let messages = messages.lock().unwrap();
    dbg!(&*messages);
    assert_eq!(
        messages.as_slice(),
        [
            ("info", "info message".to_string()),
            ("warn", "warn message".to_string()),
            ("info", "raw output".to_string()),
        ],
    );
}

#[tokio::test]
async fn has_pre_resolution_reports_whether_the_hook_is_exported() {
    let tmp = TempDir::new().expect("temp dir");
    let with_hook = tmp.path().join("with.cjs");
    std::fs::write(&with_hook, "module.exports = { hooks: { preResolution() {} } }")
        .expect("write pnpmfile");
    let without_hook = tmp.path().join("without.cjs");
    std::fs::write(&without_hook, "module.exports = { hooks: { readPackage: (pkg) => pkg } }")
        .expect("write pnpmfile");
    let failing = tmp.path().join("failing.cjs");
    std::fs::write(&failing, "throw new Error('broken pnpmfile')").expect("write pnpmfile");

    let has_pre_resolution =
        async |file| pnpm_hooks::node_runtime::NodeJsHooks::new(file).has_pre_resolution().await;
    assert!(has_pre_resolution(with_hook).await.expect("query the hook"));
    assert!(!has_pre_resolution(without_hook).await.expect("query the hook"));
    assert!(has_pre_resolution(failing).await.is_err());
}

#[tokio::test]
async fn pre_resolution_loads_js_as_esm_from_the_nearest_package_scope() {
    let tmp = TempDir::new().expect("temp dir");
    std::fs::write(tmp.path().join("package.json"), r#"{"type":"commonjs"}"#)
        .expect("write outer package manifest");
    let hooks_dir = tmp.path().join("hooks");
    std::fs::create_dir(&hooks_dir).expect("create hooks dir");
    std::fs::write(hooks_dir.join("package.json"), r#"{"type":"module"}"#)
        .expect("write nearest package manifest");
    let pnpmfile_path = hooks_dir.join("pnpmfile.js");
    std::fs::write(
        &pnpmfile_path,
        r"
await Promise.resolve();
export const hooks = { preResolution };

function preResolution(ctx, logger) {
  if (ctx.lockfileDir !== '/test/lockfile') throw new Error('wrong lockfileDir');
  logger.info('package-scoped ESM preResolution loaded');
}
",
    )
    .expect("write pnpmfile");

    let hooks = pnpm_hooks::node_runtime::NodeJsHooks::new(pnpmfile_path);
    let ctx = pnpm_hooks::PreResolutionHookContext {
        wanted_lockfile: serde_json::json!({}),
        current_lockfile: serde_json::json!({}),
        exists_current_lockfile: false,
        exists_non_empty_wanted_lockfile: false,
        lockfile_dir: "/test/lockfile".to_string(),
        store_dir: "/test/store".to_string(),
        registries: serde_json::json!({ "default": "http://localhost:1234/" }),
    };
    let info_messages = Arc::new(Mutex::new(Vec::new()));
    let captured_info_messages = Arc::clone(&info_messages);
    hooks
        .pre_resolution(
            ctx,
            pnpm_hooks::PreResolutionHookLogger {
                info: Arc::new(move |message| {
                    captured_info_messages
                        .lock()
                        .unwrap()
                        .push(message);
                }),
                warn: Arc::new(|_| {}),
            },
        )
        .await
        .expect("run preResolution");

    let info_messages = info_messages.lock().unwrap();
    dbg!(&*info_messages);
    assert_eq!(info_messages.as_slice(), ["package-scoped ESM preResolution loaded"]);
}

#[tokio::test]
async fn custom_resolver_should_refresh_resolution_receives_dep_path_and_snapshot() {
    let tmp = TempDir::new().expect("temp dir");
    let hooks =
        pnpm_hooks::node_runtime::NodeJsHooks::new(write_custom_resolvers_pnpmfile(tmp.path()));
    let resolvers = hooks.get_custom_resolvers().await.expect("load resolvers");
    let snapshot = serde_json::json!({ "resolution": { "integrity": "sha512-x" } });

    let matching: pnpm_lockfile::PackageKey = "refresh-me@1.0.0".parse().expect("valid dep path");
    let other: pnpm_lockfile::PackageKey = "other@1.0.0".parse().expect("valid dep path");

    assert!(
        resolvers[0]
            .should_refresh_resolution(&matching, snapshot.clone())
            .await
            .expect("shouldRefreshResolution"),
    );
    assert!(
        !resolvers[0]
            .should_refresh_resolution(&other, snapshot)
            .await
            .expect("shouldRefreshResolution"),
    );
}

#[tokio::test]
async fn after_all_resolved_returning_undefined_null_or_non_object_fails() {
    for (source, expected_msg) in [
        (
            "module.exports = { hooks: { afterAllResolved (lockfile) { lockfile.foo = 1; } } }",
            "The afterAllResolved hook returned undefined",
        ),
        (
            "module.exports = { hooks: { afterAllResolved () { return null; } } }",
            "The afterAllResolved hook returned undefined",
        ),
        (
            "module.exports = { hooks: { afterAllResolved () { return []; } } }",
            "The afterAllResolved hook did not return a lockfile object",
        ),
    ] {
        let tmp = TempDir::new().expect("temp dir");
        let pnpmfile_path = tmp.path().join(".pnpmfile.cjs");
        std::fs::write(&pnpmfile_path, source).expect("write pnpmfile");

        let hooks = pnpm_hooks::node_runtime::NodeJsHooks::new(pnpmfile_path);
        let err = hooks
            .after_all_resolved(
                serde_json::json!({ "lockfileVersion": "9.0" }),
                super::noop_context(),
            )
            .await
            .expect_err("invalid afterAllResolved return must fail");

        assert!(
            matches!(
                &err,
                pnpm_hooks::HookError::BadAfterAllResolvedReturn { message }
                    if message == expected_msg
            ),
            "unexpected error for `{source}`: {err:?}",
        );
    }
}
