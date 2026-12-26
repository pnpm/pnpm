use super::{
    Resolver,
    cache::{
        CachedResolution,
        StoreCandidate,
        store_resolution_candidate,
    },
    config_cache::ActiveConfig,
    limits::{
        CancelOnDrop,
        CancelToken,
        GRAPH_TOO_LARGE_CODE,
        GraphLimitTracker,
        RESOLVE_TIMEOUT_CODE,
        ResolvePermit,
        STREAM_CHANNEL_CAPACITY,
        lockfile_exceeds_graph_limit,
    },
    protocol::ResolveRequest,
    resolve,
    wire::{
        AbortOnDrop,
        KEEPALIVE_INTERVAL,
        LockfileOrigin,
        StreamObserver,
        TarballRouter,
        error_frame_with_code,
        ndjson_stream_response,
        osv_violations_for_lockfile_until,
        progress_frame,
        try_done_frame_with_allowed_picks_until,
        violations_frame,
    },
};
use axum::response::Response;
use pnpm_lockfile::Lockfile;
use pnpm_network::{
    AuthHeaders,
    ThrottledClient,
};
use pnpm_resolving_resolver_base::PackageVersionGuard;
use pnpr_osv::OsvIndex;
use pnpr_route::Footprint;
use std::{
    collections::HashMap,
    sync::{
        Arc,
        Mutex,
    },
    time::Duration,
};
use tokio::time::Instant;

pub(super) struct TerminalSender {
    tx: tokio::sync::mpsc::Sender<Vec<u8>>,
    slot: tokio::sync::mpsc::OwnedPermit<Vec<u8>>,
    cancel: CancelToken,
    _cancel_on_drop: CancelOnDrop,
}

impl TerminalSender {
    pub(super) fn reserve_until(
        tx: tokio::sync::mpsc::Sender<Vec<u8>>,
        deadline: Instant,
    ) -> (Self, CancelToken) {
        let slot = tx
            .clone()
            .try_reserve_owned()
            .expect("stream channel must reserve one slot for the terminal frame");
        let (cancel, cancel_on_drop) = CancelToken::new(deadline);
        let observer_cancel = cancel.clone();
        (Self { tx, slot, cancel, _cancel_on_drop: cancel_on_drop }, observer_cancel)
    }

    #[cfg(test)]
    pub(super) fn reserve(tx: tokio::sync::mpsc::Sender<Vec<u8>>) -> Self {
        Self::reserve_until(tx, Instant::now() + Duration::from_secs(3600)).0
    }

    async fn closed(&self) {
        self.tx.closed().await;
    }

    fn is_closed(&self) -> bool {
        self.tx.is_closed()
    }

    fn cancel(&self) {
        self.cancel.cancel();
    }

    fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    fn send_frame(self, frame: Vec<u8>) {
        let _ = self.slot.send(frame);
    }
}

pub(super) enum CacheScope {
    Pending(u64),
    Key(Option<String>),
}

impl CacheScope {
    pub(super) fn key(&self) -> Option<&String> {
        match self {
            CacheScope::Pending(_) => None,
            CacheScope::Key(key) => key.as_ref(),
        }
    }
}

pub(super) struct StreamedResolveInputs {
    pub(super) config: ActiveConfig,
    pub(super) request: ResolveRequest,
    pub(super) request_auth: Arc<AuthHeaders>,
    pub(super) tarball_router: TarballRouter,
    pub(super) footprint: Arc<Mutex<Footprint>>,
    pub(super) cache_scope: CacheScope,
    pub(super) permit: Arc<ResolvePermit>,
    pub(super) deadline: Instant,
}

pub(super) struct StreamCacheTarget {
    pub(super) entries: Arc<Mutex<HashMap<String, Vec<CachedResolution>>>>,
    pub(super) ttl: Duration,
    pub(super) secret: Arc<[u8]>,
    pub(super) metrics: Arc<crate::server::ServerMetrics>,
}

/// Spawn resolution onto a bounded frame channel whose response body aborts
/// the task (releasing permits and temp workspace) when the client disconnects.
pub(super) fn stream_resolve_response(
    runtime: &Resolver,
    inputs: StreamedResolveInputs,
) -> Response {
    let package_version_guard = runtime.osv_index
        .as_ref()
        .map(|index| Arc::clone(index) as Arc<dyn PackageVersionGuard>);
    let (tx, rx) = tokio::sync::mpsc::channel::<Vec<u8>>(STREAM_CHANNEL_CAPACITY);
    let (terminal, cancel) = TerminalSender::reserve_until(tx.clone(), inputs.deadline);
    let max_npm_packages = runtime.limits.max_npm_packages;
    let graph_limit = GraphLimitTracker::new(max_npm_packages);
    let observer: Arc<dyn pnpm_package_manager::ResolutionObserver> = Arc::new(StreamObserver {
        tx: tx.clone(),
        package_version_guard,
        tarball_router: inputs.tarball_router.clone(),
        graph_limit: Arc::clone(&graph_limit),
        cancel,
    });
    let keepalive = tx;
    let task = StreamedResolve {
        client: Arc::clone(&runtime.client),
        observer,
        graph_limit,
        osv_index: runtime.osv_index.as_ref().map(Arc::clone),
        cache: StreamCacheTarget {
            entries: Arc::clone(&runtime.cache.entries),
            ttl: runtime.cache.ttl,
            secret: Arc::clone(&runtime.cache.secret),
            metrics: Arc::clone(&runtime.cache.metrics),
        },
        terminal,
        inputs,
        max_npm_packages,
    };
    let handle = tokio::spawn(crate::server::carry_pinned_routing(async move {
        tokio::select! {
            () = stream_resolution(task) => {},
            () = send_keepalives(&keepalive, KEEPALIVE_INTERVAL) => {},
        }
    }));
    ndjson_stream_response(rx, AbortOnDrop(handle.abort_handle()))
}

/// Send a `progress` frame every `interval` until the client hangs up. Never
/// returns otherwise: the resolve task drops it when the resolution ends.
pub(super) async fn send_keepalives(tx: &tokio::sync::mpsc::Sender<Vec<u8>>, interval: Duration) {
    let mut ticks = tokio::time::interval_at(tokio::time::Instant::now() + interval, interval);
    loop {
        tokio::select! {
            () = tx.closed() => return,
            _ = ticks.tick() => {
                if matches!(
                    tx.try_send(progress_frame()),
                    Err(tokio::sync::mpsc::error::TrySendError::Closed(_)),
                ) {
                    return;
                }
            }
        }
    }
}

/// Everything the detached resolve task carries away from the request.
pub(super) struct StreamedResolve {
    pub(super) client: Arc<ThrottledClient>,
    pub(super) observer: Arc<dyn pnpm_package_manager::ResolutionObserver>,
    pub(super) graph_limit: Arc<GraphLimitTracker>,
    pub(super) osv_index: Option<Arc<OsvIndex>>,
    pub(super) cache: StreamCacheTarget,
    pub(super) terminal: TerminalSender,
    pub(super) inputs: StreamedResolveInputs,
    pub(super) max_npm_packages: usize,
}

enum BoundedResolveOutcome {
    Disconnected,
    TimedOut,
    GraphTooLarge(String),
    Completed(Box<Result<super::resolve::ResolveResult, super::resolve::ResolveError>>),
}

async fn run_bounded_resolve(task: &StreamedResolve) -> BoundedResolveOutcome {
    let resolve_call = resolve::resolve(
        &task.inputs.config,
        &task.client,
        &task.inputs.request,
        &task.inputs.request_auth,
        Arc::clone(&task.observer),
    );
    let mut resolve_fut = std::pin::pin!(resolve_call);
    let notified = task.graph_limit.notified();
    let mut graph_exceeded = std::pin::pin!(notified);
    graph_exceeded.as_mut().enable();
    if task.graph_limit.is_exceeded() {
        return BoundedResolveOutcome::GraphTooLarge(task.graph_limit.error_message());
    }
    tokio::select! {
        biased;
        () = task.terminal.closed() => {
            task.terminal.cancel();
            BoundedResolveOutcome::Disconnected
        }
        () = &mut graph_exceeded => {
            task.terminal.cancel();
            BoundedResolveOutcome::GraphTooLarge(task.graph_limit.error_message())
        }
        () = tokio::time::sleep_until(task.inputs.deadline) => {
            task.terminal.cancel();
            BoundedResolveOutcome::TimedOut
        }
        resolved = &mut resolve_fut => classify_completed_resolve(task, resolved),
    }
}

fn classify_completed_resolve(
    task: &StreamedResolve,
    resolved: Result<super::resolve::ResolveResult, super::resolve::ResolveError>,
) -> BoundedResolveOutcome {
    if task.terminal.is_closed() {
        return BoundedResolveOutcome::Disconnected;
    }
    if task.graph_limit.is_exceeded() {
        return BoundedResolveOutcome::GraphTooLarge(task.graph_limit.error_message());
    }
    let timed_out = task.terminal.is_cancelled()
        || matches!(
            &resolved,
            Err(super::resolve::ResolveError::Install { code: Some(code), .. })
                if code == RESOLVE_TIMEOUT_CODE,
        );
    if timed_out {
        return BoundedResolveOutcome::TimedOut;
    }
    BoundedResolveOutcome::Completed(Box::new(resolved))
}

fn send_timeout_frame(terminal: TerminalSender) {
    let frame = error_frame_with_code("resolution timed out", Some(RESOLVE_TIMEOUT_CODE));
    terminal.send_frame(frame);
}

pub(super) fn send_before_deadline(terminal: TerminalSender, deadline: Instant, frame: Vec<u8>) {
    if Instant::now() < deadline {
        terminal.send_frame(frame);
    } else {
        send_timeout_frame(terminal);
    }
}

impl StreamedResolve {
    fn into_finalizer(self) -> (TerminalSender, Instant, ResolutionFinalizer) {
        let Self {
            client: _,
            observer,
            graph_limit: _,
            osv_index,
            cache,
            terminal,
            inputs,
            max_npm_packages,
        } = self;
        drop(observer);
        let deadline = inputs.deadline;
        let finalizer = ResolutionFinalizer { osv_index, cache, inputs, max_npm_packages };
        (terminal, deadline, finalizer)
    }
}

pub(super) async fn finish_before_deadline(
    task: StreamedResolve,
    resolved: Result<super::resolve::ResolveResult, super::resolve::ResolveError>,
) {
    let (terminal, deadline, finalizer) = task.into_finalizer();
    let (cancel, _cancel_on_drop) = CancelToken::new(deadline);
    let worker_cancel = cancel.clone();
    let mut finishing =
        tokio::task::spawn_blocking(move || finalizer.finish(resolved, &worker_cancel));
    tokio::select! {
        biased;
        () = terminal.closed() => cancel.cancel(),
        () = tokio::time::sleep_until(deadline) => {
            cancel.cancel();
            send_timeout_frame(terminal);
        }
        joined = &mut finishing => match joined {
            Ok(Some(frame)) => send_before_deadline(terminal, deadline, frame),
            Ok(None) => send_timeout_frame(terminal),
            Err(err) => {
                send_before_deadline(terminal, deadline, error_frame_with_code(&err.to_string(), None));
            }
        },
    }
}

pub(super) async fn stream_resolution(task: StreamedResolve) {
    let deadline = task.inputs.deadline;
    let resolved = match run_bounded_resolve(&task).await {
        BoundedResolveOutcome::Disconnected => return,
        BoundedResolveOutcome::TimedOut => {
            send_timeout_frame(task.terminal);
            return;
        }
        BoundedResolveOutcome::GraphTooLarge(message) => {
            send_before_deadline(
                task.terminal,
                deadline,
                error_frame_with_code(&message, Some(GRAPH_TOO_LARGE_CODE)),
            );
            return;
        }
        BoundedResolveOutcome::Completed(resolved) => *resolved,
    };
    finish_before_deadline(task, resolved).await;
}

pub(super) struct ResolutionFinalizer {
    pub(super) osv_index: Option<Arc<OsvIndex>>,
    pub(super) cache: StreamCacheTarget,
    pub(super) inputs: StreamedResolveInputs,
    pub(super) max_npm_packages: usize,
}

impl ResolutionFinalizer {
    pub(super) fn finish(
        &self,
        resolved: Result<super::resolve::ResolveResult, super::resolve::ResolveError>,
        cancel: &CancelToken,
    ) -> Option<Vec<u8>> {
        if cancel.is_cancelled() {
            return None;
        }
        match resolved {
            Ok(resolved) => self.finish_resolved(resolved, cancel),
            Err(err) => {
                let code = match &err {
                    super::resolve::ResolveError::Install { code, .. } => code.as_deref(),
                    _ => None,
                };
                Some(error_frame_with_code(&err.to_string(), code))
            }
        }
    }

    fn finish_resolved(
        &self,
        resolved: super::resolve::ResolveResult,
        cancel: &CancelToken,
    ) -> Option<Vec<u8>> {
        let lockfile = resolved.lockfile;
        let allowed_picks = resolved.allowed_picks;
        if let Some(message) = lockfile_exceeds_graph_limit(&lockfile, self.max_npm_packages) {
            return Some(error_frame_with_code(&message, Some(GRAPH_TOO_LARGE_CODE)));
        }
        let check_cancel = || cancel.is_cancelled();
        let lockfile = self.inputs.tarball_router.route_lockfile_until(
            &self.inputs.config,
            &lockfile,
            LockfileOrigin::Resolved { input: self.inputs.request.lockfile.as_ref() },
            &check_cancel,
        )?;
        if let Some(violations) = self.osv_violations(&lockfile, &check_cancel)? {
            return Some(violations);
        }
        let applied_policies = super::protocol::AppliedPolicies::from_request(&self.inputs.request);
        let done = match try_done_frame_with_allowed_picks_until(
            &lockfile,
            &applied_policies,
            &allowed_picks,
            &check_cancel,
        )? {
            Ok(done) => done,
            Err(error_frame) => return Some(error_frame),
        };
        if !cancel.is_cancelled()
            && let Some(key) = self.inputs.cache_scope.key().cloned()
        {
            self.store_candidate(key, lockfile, allowed_picks);
        }
        Some(done)
    }

    #[expect(
        clippy::option_option,
        reason = "outer `None` is a cancelled check, inner `None` a lockfile with no violations"
    )]
    fn osv_violations(
        &self,
        lockfile: &Lockfile,
        should_cancel: &dyn Fn() -> bool,
    ) -> Option<Option<Vec<u8>>> {
        let Some(osv_index) = self.osv_index.as_ref() else {
            return Some(None);
        };
        let violations = osv_violations_for_lockfile_until(osv_index, lockfile, should_cancel)?;
        Some((!violations.is_empty()).then(|| violations_frame(&violations)))
    }

    fn store_candidate(&self, key: String, lockfile: Lockfile, allowed_picks: Vec<String>) {
        store_resolution_candidate(StoreCandidate {
            cache: &self.cache.entries,
            cache_ttl: self.cache.ttl,
            key,
            footprint: &self.inputs.footprint,
            cache_secret: &self.cache.secret,
            lockfile,
            allowed_picks,
            metrics: &self.cache.metrics,
        });
    }
}
