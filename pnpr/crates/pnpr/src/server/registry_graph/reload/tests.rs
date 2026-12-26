use super::{
    super::{
        super::{
            AppState,
            grant_directory::{
                reload_grants,
                reload_written_grants,
            },
            routing::state_and_router,
        },
        RoutingSnapshot,
    },
    publish_with_grants,
    reload_graph,
};
use pnpr_auth::AuthState;
use pnpr_policy::Identity;
use serde_json::{
    Value,
    json,
};
use std::sync::Arc;
use tempfile::TempDir;

/// A registry under the key `vault`, whose grants let `readers` read it.
fn vault(namespace: &str, readers: &str) -> Value {
    json!({
        "registries": {
            "vault": { "type": "hosted", "namespace": namespace, "access": readers },
        },
    })
}

fn anyone_reads_vault(snapshot: &RoutingSnapshot) -> bool {
    snapshot.hosted["vault"].rules.any_access_admits(&Identity::Anonymous)
}

/// A replica that serves `before`, and the snapshot its requests pinned.
async fn replica(dir: &TempDir, before: &Value) -> (AppState, Arc<RoutingSnapshot>) {
    let path = dir.path().join("pnpr.yaml");
    std::fs::write(&path, "storage: ./store\n").unwrap();
    let config = pnpr_fixtures::load_seeded_config(&path, "127.0.0.1:0".parse().unwrap(), None);
    pnpr_fixtures::write_graph(&config.storage, before).await;
    let state = state_and_router(config, AuthState::in_memory(), None).unwrap().0;
    follow(&state).await;
    assert!(reload_grants(&state).await);
    let pinned = state.inner.current_routing();
    (state, pinned)
}

async fn follow(state: &AppState) {
    let graph = state.inner.identity.managed.graph.as_ref().unwrap();
    assert!(reload_graph(state, graph).await);
}

#[tokio::test]
async fn a_new_graph_is_never_served_with_the_grants_of_the_one_before() {
    let dir = TempDir::new().unwrap();
    let (state, pinned) = replica(&dir, &vault("before", "$all")).await;
    assert!(anyone_reads_vault(&pinned));

    let after = vault("after", "alice");
    pnpr_fixtures::write_graph(&state.inner.config.storage, &after).await;
    follow(&state).await;
    assert!(!anyone_reads_vault(&state.inner.current_routing()));
}

#[tokio::test]
async fn the_grants_of_a_new_graph_never_open_the_one_before() {
    let dir = TempDir::new().unwrap();
    let (state, pinned) = replica(&dir, &vault("before", "alice")).await;
    assert!(!anyone_reads_vault(&pinned));

    let after = vault("after", "$all");
    pnpr_fixtures::write_graph(&state.inner.config.storage, &after).await;
    follow(&state).await;
    assert!(anyone_reads_vault(&state.inner.current_routing()));
    assert!(!anyone_reads_vault(&pinned));
}

#[tokio::test]
async fn the_grants_of_an_unadopted_graph_wait_for_it() {
    let dir = TempDir::new().unwrap();
    let (state, served) = replica(&dir, &vault("before", "alice")).await;
    let after = vault("after", "$all");
    pnpr_fixtures::write_graph(&state.inner.config.storage, &after).await;

    assert!(!reload_grants(&state).await);
    let routing = pnpr_config::RoutingConfig::clone(&served);
    assert!(publish_with_grants(&state, routing, served.generation).await.is_none());
    assert!(!anyone_reads_vault(&state.inner.current_routing()));

    reload_written_grants(&state).await.unwrap();
    assert!(anyone_reads_vault(&state.inner.current_routing()));
    assert!(!anyone_reads_vault(&served));
}

#[tokio::test]
async fn a_revocation_applies_without_a_graph_poll() {
    let dir = TempDir::new().unwrap();
    let (state, served) = replica(&dir, &vault("before", "$all")).await;
    let storage = &state.inner.storage;
    for grant in storage
        .read_grants(None)
        .await
        .unwrap()
        .unwrap()
        .grants
    {
        storage.remove_grant(&grant.id, None).await.unwrap();
    }
    assert!(reload_grants(&state).await);
    assert!(!anyone_reads_vault(&served));
}
