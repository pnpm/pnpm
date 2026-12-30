use crate::{
    HookError,
    worker::NodeWorker,
};
use async_trait::async_trait;
use serde_json::Value;
use std::{
    path::PathBuf,
    sync::Arc,
};
use tokio::sync::OnceCell;

/// Runs `.pnpmfile.{cjs,js,mjs}` hooks via Node.js.
///
/// Every hook is served by a long-lived [`NodeWorker`] (spawned lazily, once
/// per pnpmfile), so the pnpmfile is evaluated once and the per-package
/// `readPackage` calls on the resolution hot path don't each pay a `node`
/// startup.
pub struct NodeJsHooks {
    pub file: PathBuf,
    worker: OnceCell<Result<Arc<NodeWorker>, HookError>>,
    has_scanner: OnceCell<Result<bool, HookError>>,
    has_after_all_resolved: OnceCell<Result<bool, HookError>>,
}

impl NodeJsHooks {
    #[must_use]
    pub fn new(file: PathBuf) -> Self {
        NodeJsHooks {
            file,
            has_scanner: OnceCell::new(),
            worker: OnceCell::new(),
            has_after_all_resolved: OnceCell::new(),
        }
    }

    /// The worker process, spawned on first use and reused thereafter. A spawn
    /// failure is cached and surfaced to every hook call.
    async fn worker(&self) -> Result<Arc<NodeWorker>, HookError> {
        self.worker.get_or_init(|| NodeWorker::spawn(&self.file)).await.clone()
    }

    /// Bind `log` to this pnpmfile, so each message names where it came from.
    fn log_fn(&self, log: crate::HookLogFn) -> crate::LogFn {
        let file = self.file.clone();
        Arc::new(move |message| log(&file, message))
    }
}

#[async_trait]
impl crate::PnpmfileHooks for NodeJsHooks {
    async fn read_package(
        &self,
        pkg: Value,
        ctx: crate::HookContext,
    ) -> Result<crate::ReadPackageResult, HookError> {
        self.worker().await?
            .call("readPackage", pkg, self.log_fn(ctx.log))
            .await
            .map(Arc::new)
    }

    async fn after_all_resolved(
        &self,
        lockfile: Value,
        ctx: crate::HookContext,
    ) -> Result<Value, HookError> {
        self.worker().await?
            .call("afterAllResolved", lockfile, self.log_fn(ctx.log))
            .await
    }

    async fn update_config(
        &self,
        config: Value,
        ctx: crate::HookContext,
    ) -> Result<Value, HookError> {
        self.worker().await?
            .call("updateConfig", config, self.log_fn(ctx.log))
            .await
    }

    async fn before_packing(
        &self,
        manifest: Value,
        dir: &std::path::Path,
        ctx: crate::HookContext,
    ) -> Result<Value, HookError> {
        self.worker().await?
            .call_before_packing(manifest, &dir.to_string_lossy(), self.log_fn(ctx.log))
            .await
    }

    async fn pre_resolution(
        &self,
        ctx: crate::PreResolutionHookContext,
        logger: crate::PreResolutionHookLogger,
    ) -> Result<crate::PreResolutionHookContext, HookError> {
        let payload = serde_json::json!({
            "wantedLockfile": ctx.wanted_lockfile,
            "currentLockfile": ctx.current_lockfile,
            "existsCurrentLockfile": ctx.exists_current_lockfile,
            "existsNonEmptyWantedLockfile": ctx.exists_non_empty_wanted_lockfile,
            "lockfileDir": ctx.lockfile_dir,
            "storeDir": ctx.store_dir,
            "registries": ctx.registries,
        });
        let mut lockfiles = self.worker().await?.call_pre_resolution(payload, logger).await?;
        let mut take = |field: &str| {
            lockfiles
                .get_mut(field)
                .map(Value::take)
                .unwrap_or_default()
        };
        Ok(crate::PreResolutionHookContext {
            wanted_lockfile: take("wantedLockfile"),
            current_lockfile: take("currentLockfile"),
            ..ctx
        })
    }

    async fn ignored_hooks(&self) -> Vec<crate::IgnoredHook> {
        match self.worker().await {
            Ok(worker) => worker.ignored_hooks().await,
            Err(_) => Vec::new(),
        }
    }

    async fn has_read_package(&self) -> Result<bool, HookError> {
        self.worker().await?.has_read_package().await
    }

    async fn has_after_all_resolved(&self) -> Result<bool, HookError> {
        self.has_after_all_resolved
            .get_or_init(|| async { self.worker().await?.has_after_all_resolved().await })
            .await
            .clone()
    }

    async fn has_scanner(&self) -> Result<bool, HookError> {
        self.has_scanner
            .get_or_init(|| async { self.worker().await?.has_scanner().await })
            .await
            .clone()
    }

    async fn scan_packages(&self, packages: &Value) -> Result<Vec<crate::Advisory>, HookError> {
        self.worker().await?.scan_packages(packages).await
    }

    async fn has_pre_resolution(&self) -> Result<bool, HookError> {
        self.worker().await?.has_pre_resolution().await
    }

    async fn calculate_pnpmfile_checksum(&self) -> Option<String> {
        // Gate on the loaded module exporting `hooks`, mirroring pnpm's
        // `entries.some(entry => entry.hooks != null)`. The checksum
        // value itself is a pure hash of the pnpmfile's normalized
        // bytes, only this gate needs to consult the evaluated module.
        let worker = self.worker().await.ok()?;
        if !worker.has_hooks().await {
            return None;
        }
        pnpm_crypto_hash::create_hash_from_file(&self.file).ok()
    }

    fn source_path(&self) -> Option<&std::path::Path> {
        Some(&self.file)
    }

    async fn get_custom_resolvers(&self) -> Result<Vec<Arc<dyn crate::CustomResolver>>, HookError> {
        let worker = self.worker().await?;
        let capabilities = worker.get_resolver_capabilities().await?;
        Ok(capabilities
            .into_iter()
            .enumerate()
            .map(|(index, capabilities)| {
                Arc::new(NodeJsCustomResolver { worker: Arc::clone(&worker), index, capabilities })
                    as Arc<dyn crate::CustomResolver>
            })
            .collect())
    }

    async fn get_custom_fetchers(&self) -> Result<Vec<Arc<dyn crate::CustomFetcher>>, HookError> {
        let worker = self.worker().await?;
        let capabilities = worker.get_fetcher_capabilities().await?;
        Ok(capabilities
            .into_iter()
            .enumerate()
            .map(|(index, capabilities)| {
                Arc::new(NodeJsCustomFetcher { worker: Arc::clone(&worker), index, capabilities })
                    as Arc<dyn crate::CustomFetcher>
            })
            .collect())
    }

    async fn get_finder_names(&self) -> Result<Vec<String>, HookError> {
        self.worker().await?.get_finder_names().await
    }

    async fn run_finder(&self, finder_name: &str, ctx: Value) -> Result<Value, HookError> {
        self.worker().await?.call_finder(finder_name, ctx).await
    }
}

pub struct NodeJsCustomResolver {
    worker: Arc<NodeWorker>,
    index: usize,
    capabilities: crate::worker::ResolverCapabilities,
}

#[async_trait]
impl crate::CustomResolver for NodeJsCustomResolver {
    fn has_can_resolve(&self) -> bool {
        self.capabilities.can_resolve
    }

    fn has_resolve(&self) -> bool {
        self.capabilities.resolve
    }

    fn has_should_refresh_resolution(&self) -> bool {
        self.capabilities.should_refresh_resolution
    }

    async fn can_resolve(&self, wanted_dependency: Value) -> Result<bool, HookError> {
        let res = self.worker.call_resolver(
            self.index,
            "canResolve",
            serde_json::json!([wanted_dependency]),
            Arc::new(|_| {}),
        )
        .await?;
        Ok(res.as_bool().unwrap_or(false))
    }

    async fn resolve(&self, wanted_dependency: Value, opts: Value) -> Result<Value, HookError> {
        self.worker.call_resolver(
            self.index,
            "resolve",
            serde_json::json!([wanted_dependency, opts]),
            Arc::new(|_| {}),
        )
        .await
    }

    async fn should_refresh_resolution(
        &self,
        dep_path: &pnpm_lockfile::PackageKey,
        pkg_snapshot: Value,
    ) -> Result<bool, HookError> {
        let res = self.worker.call_resolver(
            self.index,
            "shouldRefreshResolution",
            serde_json::json!([dep_path.to_string(), pkg_snapshot]),
            Arc::new(|_| {}),
        )
        .await?;
        Ok(res.as_bool().unwrap_or(false))
    }
}

pub struct NodeJsCustomFetcher {
    worker: Arc<NodeWorker>,
    index: usize,
    capabilities: crate::worker::FetcherCapabilities,
}

#[async_trait]
impl crate::CustomFetcher for NodeJsCustomFetcher {
    fn has_can_fetch(&self) -> bool {
        self.capabilities.can_fetch
    }

    fn has_fetch(&self) -> bool {
        self.capabilities.fetch
    }

    async fn can_fetch(&self, pkg_id: &str, resolution: Value) -> Result<bool, HookError> {
        let (can_fetch, _) = self.can_fetch_with_resolution(pkg_id, resolution).await?;
        Ok(can_fetch)
    }

    async fn can_fetch_with_resolution(
        &self,
        pkg_id: &str,
        resolution: Value,
    ) -> Result<(bool, Value), HookError> {
        let response = self.worker.call_fetcher(
            self.index,
            "canFetch",
            serde_json::json!([pkg_id, &resolution]),
            Arc::new(|_| {}),
            None,
        )
        .await?;
        let can_fetch = response.get("value").is_some_and(is_js_truthy);
        // A worker that answers without a `resolution` (the reply shape for a
        // fetcher whose `canFetch` went missing between capability probe and
        // call) leaves the caller's resolution untouched rather than blanking
        // it for every fetcher behind this one.
        let resolution = response
            .get("resolution")
            .cloned()
            .unwrap_or(resolution);
        Ok((can_fetch, resolution))
    }

    async fn fetch(
        &self,
        _pkg_id: &str,
        resolution: Value,
        opts: Value,
    ) -> Result<Value, HookError> {
        self.call_fetch(resolution, opts, None).await
    }

    async fn fetch_with_callbacks(
        &self,
        _pkg_id: &str,
        resolution: Value,
        opts: Value,
        callbacks: crate::FetcherCallbackSender,
    ) -> Result<Value, HookError> {
        self.call_fetch(resolution, opts, Some(callbacks)).await
    }
}

impl NodeJsCustomFetcher {
    /// The payload is positional to match the TypeScript hook signature
    /// `fetch(cafs, resolution, opts, fetchers)`. Slots 0 and 3 are placeholders
    /// the worker fills in: with `callbacks`, it substitutes a CAFS handle and
    /// the native tarball fetchers before calling the hook; without them, the
    /// hook sees `null` in both and answers with a `delegate` envelope instead.
    #[cfg_attr(
        dylint_lib = "perfectionist",
        expect(
            perfectionist::constant_branch_parameter,
            reason = "`callbacks` passes through to the worker; the only branch that names it is an `.await` desugaring"
        )
    )]
    async fn call_fetch(
        &self,
        resolution: Value,
        opts: Value,
        callbacks: Option<crate::FetcherCallbackSender>,
    ) -> Result<Value, HookError> {
        self.worker.call_fetcher(
            self.index,
            "fetch",
            serde_json::json!([Value::Null, resolution, opts, Value::Null]),
            Arc::new(|_| {}),
            callbacks,
        )
        .await
    }
}

/// Match JavaScript's truthiness rules for JSON-representable values.
/// Falsy: `null`, `false`, `0`, `""`. Everything else is truthy.
fn is_js_truthy(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => false,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}
