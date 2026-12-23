use super::{
    AppState,
    grant_directory::{
        GrantState,
        reload_grants,
    },
    registry_graph::{
        GraphState,
        reload_graph,
    },
    scim::{
        ScimState,
        reload_directory,
    },
    session_store::reload_sessions,
    team_directory::{
        TeamState,
        reload_teams,
    },
};
use pnpr_config::{
    Config,
    GraphSource,
};
use pnpr_error::RegistryError;
use std::{
    future::Future,
    sync::{
        Arc,
        Mutex,
        PoisonError,
        atomic::{
            AtomicU64,
            Ordering,
        },
    },
    time::Duration,
};
use tokio::{
    sync::OwnedMutexGuard,
    time::Instant,
};

const READ_DEADLINE: Duration = Duration::from_secs(5);

/// Minimum interval between successful request-triggered background reloads.
const STATE_TTL: Duration = Duration::from_secs(10);

/// How soon a replica tries again after a record it could not read.
const STATE_RETRY: Duration = Duration::from_secs(1);

/// How many times an edit rereads stored state after another writer replaced it
/// first.
pub(super) const WRITE_ATTEMPTS: usize = 5;

/// The state admins and identity providers manage at runtime: the registry
/// graph, the teams, the SCIM directory (`auth.scim`), and the browser
/// sessions.
///
/// The database holds them, so every replica sees the same state.
pub(super) struct ManagedState {
    /// The stored registry graph this replica follows. `None` when the config
    /// file declares the registries.
    pub(super) graph: Option<GraphState>,
    /// The account IDs the SCIM directory marks inactive. `None` without
    /// `auth.scim`.
    pub(super) scim: Option<ScimState>,
    pub(super) teams: TeamState,
    pub(super) grants: GrantState,
    /// When the state is next due for a reload. `None` before the first.
    due_at: Mutex<Option<Instant>>,
    /// Held by a reload and by every edit, so a reload that read the store
    /// before an edit cannot publish its older copy after it.
    pub(super) reload: Arc<tokio::sync::Mutex<()>>,
    /// How many reloads have finished, so a request that waited for one does
    /// not start another.
    completed_reloads: AtomicU64,
}

impl ManagedState {
    pub(super) fn new(config: &Config) -> Self {
        let graph = (config.graph_source == GraphSource::Database).then(GraphState::new);
        let scim = config.identity.auth.scim.as_ref().map(|_| ScimState::default());
        Self {
            graph,
            scim,
            teams: TeamState::default(),
            grants: GrantState::default(),
            due_at: Mutex::new(None),
            reload: Arc::default(),
            completed_reloads: AtomicU64::new(0),
        }
    }

    fn graph_is_stale(&self) -> bool {
        self.graph
            .as_ref()
            .is_some_and(|graph| !graph.is_available())
    }

    fn due_at(&self) -> Option<Instant> {
        *self.due_at.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn schedule(&self, after: Duration) {
        *self.due_at.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now() + after);
    }

    pub(super) fn schedule_retry(&self) {
        self.schedule(STATE_RETRY);
    }
}

/// Reload the managed state once it is due. The first load after startup
/// holds up the request, so no request is authorized against state this
/// replica has not read. Later reloads run in the background while requests
/// keep the current state.
pub(super) async fn refresh_managed_state(state: &AppState, patience: Patience) {
    let managed = &state.inner.identity.managed;
    match managed.due_at() {
        Some(due_at) if Instant::now() < due_at => {}
        // Past the stale limit the request could not be served from the
        // current state, so it reloads before going on, as the first one
        // does.
        Some(_) if managed.graph_is_stale() => {
            reload_stale_graph(state, patience).await;
        }
        Some(_) => {
            if let Ok(guard) = Arc::clone(&managed.reload).try_lock_owned() {
                tokio::spawn(reload_managed_state(state.clone(), guard));
            }
        }
        None => {
            let guard = Arc::clone(&managed.reload).lock_owned().await;
            if managed.due_at().is_none() {
                reload_managed_state(state.clone(), guard).await;
            }
        }
    }
}

/// How long a request waits for a reload or an edit holding the reload lock
/// when the registry graph is stale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Patience {
    /// Up to [`READ_DEADLINE`]; the request then answers with the stale state.
    Bounded,
    /// Not at all: the probes and the endpoints that repair the graph must
    /// answer while an edit holds the lock.
    None,
}

/// Reload a stale graph, unless a reload finished while this request waited
/// for the lock: its outcome stands until the next retry is due, so many
/// requests on a stale graph cause one read, not one each.
async fn reload_stale_graph(state: &AppState, patience: Patience) {
    let managed = &state.inner.identity.managed;
    let completed = managed.completed_reloads.load(Ordering::Acquire);
    let lock = Arc::clone(&managed.reload);
    let guard = match patience {
        Patience::Bounded => {
            tokio::time::timeout(READ_DEADLINE, lock.lock_owned()).await.ok()
        }
        Patience::None => lock.try_lock_owned().ok(),
    };
    let Some(guard) = guard else { return };
    if managed.completed_reloads.load(Ordering::Acquire) != completed || !managed.graph_is_stale() {
        return;
    }
    reload_managed_state(state.clone(), guard).await;
}

/// Reload the managed state and schedule the next reload.
async fn reload_managed_state(state: AppState, _reload: OwnedMutexGuard<()>) {
    let managed = &state.inner.identity.managed;
    let records = reload_records(&state).await;
    // Only while this replica serves the stored graph: a grant on a key the
    // stored graph binds to another registry must not open the served one.
    let grants_read = records.registries_read && reload_grants(&state).await;
    managed.schedule(if records.others_read && grants_read { STATE_TTL } else { STATE_RETRY });
    managed.completed_reloads.fetch_add(1, Ordering::Release);
}

/// Which records [`reload_records`] read.
struct RecordsRead {
    /// This replica serves the stored registry graph.
    registries_read: bool,
    others_read: bool,
}

/// Reload the registry graph alongside the SCIM directory, the teams, and
/// the browser sessions.
async fn reload_records(state: &AppState) -> RecordsRead {
    let managed = &state.inner.identity.managed;
    // The sessions are read after the directory is. A directory change ends
    // sessions here on its own, and sessions read before the change would
    // bring them back.
    let identities = async {
        let directory_read = match &managed.scim {
            Some(scim) => reload_directory(state, scim).await,
            None => true,
        };
        let sessions_read = reload_sessions(state).await;
        directory_read && sessions_read
    };
    let registries = async {
        match &managed.graph {
            Some(graph) => reload_graph(state, graph).await,
            None => true,
        }
    };
    let teams = reload_teams(state);
    let (registries_read, identities_read, teams_read) =
        tokio::join!(registries, identities, teams);
    RecordsRead { registries_read, others_read: identities_read && teams_read }
}

/// Bound refresh reads without cancelling writes whose commit outcome could be unknown.
pub(super) async fn read_with_deadline<Output>(
    read: impl Future<Output = Result<Output, RegistryError>>,
) -> Result<Output, RegistryError> {
    tokio::time::timeout(READ_DEADLINE, read).await
        .map_err(|_| RegistryError::Internal {
            reason: "the managed authorization record read exceeded its deadline".to_string(),
        })?
}
