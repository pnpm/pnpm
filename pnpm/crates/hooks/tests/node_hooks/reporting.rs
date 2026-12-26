use super::{
    cjs_hooks,
    write_custom_fetchers_pnpmfile,
    write_custom_resolvers_pnpmfile,
};
use pnpm_hooks::{
    PnpmfileHooks as _,
    finder,
};
use std::sync::Arc;
use tempfile::TempDir;

type LogRecords = Arc<std::sync::Mutex<Vec<(std::path::PathBuf, String)>>>;

fn recording_context(records: &LogRecords) -> pnpm_hooks::HookContext {
    let sink = Arc::clone(records);
    pnpm_hooks::HookContext {
        log: Arc::new(move |pnpmfile: &std::path::Path, message| {
            sink.lock()
                .unwrap()
                .push((pnpmfile.to_path_buf(), message));
        }),
        dir: None,
    }
}

// A `context.log(...)` call inside readPackage is forwarded to the
// HookContext's log callback, with the pnpmfile that logged it.
#[tokio::test]
async fn worker_forwards_read_package_context_log() {
    let (hooks, _tmp) = cjs_hooks(
        r"module.exports = { hooks: { readPackage (pkg, context) {
  context.log('hello from ' + pkg.name);
  return pkg;
} } }",
    );

    let logs = LogRecords::default();
    hooks
        .read_package(
            serde_json::json!({ "name": "foo", "version": "1.0.0" }),
            recording_context(&logs),
        )
        .await
        .expect("readPackage should succeed");

    assert_eq!(
        logs.lock().unwrap().as_slice(),
        &[(hooks.file.clone(), "hello from foo".to_string())],
    );
}

#[tokio::test]
async fn combined_pnpmfiles_name_the_pnpmfile_that_logged() {
    let project_dir = TempDir::new().expect("temp dir");
    let global_dir = TempDir::new().expect("temp dir");
    let write = |dir: &TempDir, label: &str| {
        let path = dir.path().join(".pnpmfile.cjs");
        let source = format!(
            "module.exports = {{ hooks: {{ readPackage (pkg, context) {{ context.log('{label}'); return pkg; }} }} }}",
        );
        std::fs::write(&path, source).expect("write pnpmfile");
        path
    };
    let project = write(&project_dir, "project");
    let global = write(&global_dir, "global");
    let configured = [project.clone()];
    let hooks = finder::load_pnpmfiles(
        project_dir.path(),
        finder::PnpmfileSelection {
            configured: Some(&configured),
            global: Some(&global),
            ..Default::default()
        },
    )
    .expect("pnpmfiles load")
    .expect("pnpmfiles configured");

    let logs = LogRecords::default();
    hooks
        .read_package(
            serde_json::json!({ "name": "foo", "version": "1.0.0" }),
            recording_context(&logs),
        )
        .await
        .expect("readPackage should succeed");

    assert_eq!(
        logs.lock().unwrap().as_slice(),
        &[(global, "global".to_string()), (project, "project".to_string())],
    );
}

#[tokio::test]
async fn get_custom_resolvers_reports_per_resolver_capabilities() {
    let tmp = TempDir::new().expect("temp dir");
    let hooks =
        pnpm_hooks::node_runtime::NodeJsHooks::new(write_custom_resolvers_pnpmfile(tmp.path()));

    let resolvers = hooks.get_custom_resolvers().await.expect("load resolvers");

    assert_eq!(resolvers.len(), 2);
    assert!(resolvers[0].has_can_resolve());
    assert!(resolvers[0].has_resolve());
    assert!(resolvers[0].has_should_refresh_resolution());
    assert!(!resolvers[1].has_can_resolve());
    assert!(!resolvers[1].has_resolve());
    assert!(resolvers[1].has_should_refresh_resolution());
}

#[tokio::test]
async fn cjs_mixed_exports_preserve_custom_resolvers() {
    let (hooks, _tmp) = cjs_hooks(
        r"exports.hooks = {};
Object.assign(module.exports, {
  resolvers: [{ canResolve () { return true; } }],
});",
    );

    let resolvers = hooks.get_custom_resolvers().await.expect("load resolvers");

    assert_eq!(resolvers.len(), 1);
    dbg!(resolvers[0].has_can_resolve());
    assert!(resolvers[0].has_can_resolve());
}

#[tokio::test]
async fn get_custom_fetchers_reports_per_fetcher_capabilities() {
    let tmp = TempDir::new().expect("temp dir");
    let hooks =
        pnpm_hooks::node_runtime::NodeJsHooks::new(write_custom_fetchers_pnpmfile(tmp.path()));

    let fetchers = hooks.get_custom_fetchers().await.expect("load fetchers");

    assert_eq!(fetchers.len(), 2);
    assert!(fetchers[0].has_can_fetch());
    assert!(fetchers[0].has_fetch());
    assert!(fetchers[1].has_can_fetch());
    assert!(!fetchers[1].has_fetch());
}
