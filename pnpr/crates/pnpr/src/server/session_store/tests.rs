use super::{
    end_account_sessions,
    reload_sessions,
    renew_session,
    session_record,
    store_session,
};
use crate::server::{
    AppState,
    state_and_router,
};
use axum::{
    Router,
    body::Body,
    http::{
        Request,
        StatusCode,
        header,
    },
};
use pnpr_auth::{
    AuthState,
    oidc::{
        SessionBinding,
        SessionLimits,
        SessionUser,
    },
};
use pnpr_config::oidc::OidcTeamGrant;
use pnpr_storage::database::StoredSession;
use std::{
    net::SocketAddr,
    sync::Arc,
};
use tower::ServiceExt as _;

/// Binds `subject-of-<account>` to each of `ALICE` and `BOB`, and grants the
/// team `platform` to the group `eng`.
const CONFIG: &str = "
registries:
  private:
    type: hosted
auth:
  oidc:
    - name: company
      issuer: https://identity.example
      audience: client-id
      login:
        users:
          - subject: subject-of-ALICE
            userId: ALICE
          - subject: subject-of-BOB
            userId: BOB
        groups:
          teams:
            - group: eng
              teamId: platform
";

fn grant(group: &str, team_id: &str) -> OidcTeamGrant {
    OidcTeamGrant { group: group.to_string(), team_id: team_id.to_string() }
}

/// One pnpr process. Every replica of a [`Deployment`] shares its database
/// and its accounts.
struct Replica {
    state: AppState,
    router: Router,
}

impl Replica {
    async fn status(&self, request: axum::http::request::Builder) -> StatusCode {
        let request = request.body(Body::empty()).unwrap();
        self.router
            .clone()
            .oneshot(request)
            .await
            .unwrap()
            .status()
    }

    async fn authenticates(&self, session: &str) -> bool {
        let whoami =
            Request::get("/-/whoami").header(header::AUTHORIZATION, format!("Bearer {session}"));
        self.status(whoami).await == StatusCode::OK
    }

    /// A session of `user_id` in memory only, as a sign-in leaves it before
    /// it is written. It writes for `write_window` more seconds, or only
    /// reads when that is `None`.
    fn issue(&self, user_id: &str, teams: Vec<OidcTeamGrant>, write_window: Option<i64>) -> String {
        let now = jiff::Timestamp::now().as_second();
        let limits = SessionLimits {
            expires: now + 3600,
            writes_until: write_window.map(|window| now + window),
        };
        let binding = SessionBinding {
            provider: "company".to_string(),
            subject: format!("subject-of-{user_id}"),
        };
        let user = SessionUser { user_id: user_id.to_string(), teams, binding: Some(binding) };
        self.state.inner.identity.oidc.issue_session_for_tests(user, limits).unwrap()
    }

    /// Sign `user_id` in here: a session in memory, written to the database.
    async fn sign_in(&self, user_id: &str, teams: Vec<OidcTeamGrant>) -> String {
        let session = self.issue(user_id, teams, Some(600));
        store_session(&self.state, &session, Vec::new()).await.unwrap();
        session
    }

    fn can_write(&self, session: &str) -> bool {
        self.state.inner.identity.oidc
            .session_limits(session)
            .is_some_and(|limits| limits.writes_until.is_some())
    }
}

struct Deployment {
    directory: tempfile::TempDir,
    auth: AuthState,
    alice: String,
    bob: String,
}

impl Deployment {
    async fn new() -> Self {
        let directory = tempfile::TempDir::new().unwrap();
        let auth = AuthState::in_memory();
        let alice = auth.users.provision_user("alice").await.unwrap();
        let bob = auth.users.provision_user("bob").await.unwrap();
        let deployment = Deployment { directory, auth, alice, bob };
        deployment.configure(CONFIG);
        deployment
    }

    /// Write `config` as the config file the next [`Self::start`] reads.
    fn configure(&self, config: &str) {
        let config = config.replace("ALICE", &self.alice).replace("BOB", &self.bob);
        std::fs::write(self.directory.path().join("config.yaml"), config).unwrap();
    }

    /// A process that starts now, as a restart or another replica does.
    fn start(&self) -> Replica {
        let config = pnpr_fixtures::load_seeded_config(
            &self.directory.path().join("config.yaml"),
            "127.0.0.1:0".parse::<SocketAddr>().unwrap(),
            Some("https://registry.example".to_string()),
        );
        let auth = AuthState {
            users: Arc::clone(&self.auth.users),
            tokens: Arc::clone(&self.auth.tokens),
        };
        let (state, router) = state_and_router(config, auth, None).unwrap();
        Replica { state, router }
    }
}

#[tokio::test]
async fn a_session_outlives_the_process_that_issued_it() {
    let deployment = Deployment::new().await;
    let teams = vec![grant("eng", "platform")];
    let session = deployment.start().sign_in(&deployment.alice, teams.clone()).await;

    let restarted = deployment.start();

    assert!(restarted.authenticates(&session).await);
    assert!(restarted.can_write(&session));
    let oidc = &restarted.state.inner.identity.oidc;
    let user = oidc.session(&session).unwrap().unwrap();
    assert_eq!(user.teams, teams);
}

#[tokio::test]
async fn a_renewal_and_its_spent_proof_outlive_the_process() {
    let deployment = Deployment::new().await;
    let replica = deployment.start();
    let session = replica.issue(&deployment.alice, Vec::new(), None);
    store_session(&replica.state, &session, Vec::new()).await.unwrap();
    let proof = replica.sign_in(&deployment.alice, Vec::new()).await;
    assert!(!replica.can_write(&session));

    let renewed = renew_session(&replica.state, &session, &proof).await.unwrap();
    assert_eq!(renewed.as_deref(), Some(deployment.alice.as_str()));
    let refused = renew_session(&replica.state, &session, &proof).await.unwrap();
    assert_eq!(refused, None, "a proof renews once");

    let restarted = deployment.start();
    assert!(restarted.authenticates(&session).await);
    assert!(restarted.can_write(&session));
    assert!(!restarted.authenticates(&proof).await);
}

#[tokio::test]
async fn a_sign_out_reaches_the_other_replicas() {
    let deployment = Deployment::new().await;
    let (first, second) = (deployment.start(), deployment.start());
    let session = first.sign_in(&deployment.alice, Vec::new()).await;
    assert!(reload_sessions(&second.state).await);
    assert!(second.authenticates(&session).await);

    let sign_out = Request::delete(format!("/-/user/token/{session}"))
        .header(header::AUTHORIZATION, format!("Bearer {session}"));
    assert_eq!(first.status(sign_out).await, StatusCode::OK);

    assert!(!first.authenticates(&session).await);
    assert!(reload_sessions(&second.state).await);
    assert!(!second.authenticates(&session).await);
    assert!(!deployment.start().authenticates(&session).await);
}

#[tokio::test]
async fn ending_an_accounts_sessions_reaches_the_ones_another_replica_issued() {
    let deployment = Deployment::new().await;
    let (first, second) = (deployment.start(), deployment.start());
    let session = first.sign_in(&deployment.alice, Vec::new()).await;
    let kept = first.sign_in(&deployment.bob, Vec::new()).await;

    // The second replica has not read the session yet.
    end_account_sessions(&second.state, &deployment.alice).await.unwrap();

    assert!(reload_sessions(&first.state).await);
    assert!(!first.authenticates(&session).await);
    assert!(first.authenticates(&kept).await);
}

#[tokio::test]
async fn a_reload_keeps_a_session_that_is_not_stored_yet() {
    let deployment = Deployment::new().await;
    let replica = deployment.start();
    let stored = replica.sign_in(&deployment.alice, Vec::new()).await;
    let pending = replica.issue(&deployment.alice, Vec::new(), Some(600));

    // Another replica's write moves the generation, so the reload replaces
    // what this one holds.
    deployment
        .start()
        .sign_in(&deployment.bob, Vec::new())
        .await;
    assert!(reload_sessions(&replica.state).await);

    assert!(replica.authenticates(&stored).await);
    assert!(replica.authenticates(&pending).await);
}

#[tokio::test]
async fn a_restart_ends_a_session_whose_binding_left_the_config() {
    let deployment = Deployment::new().await;
    let replica = deployment.start();
    let unbound = replica.sign_in(&deployment.alice, Vec::new()).await;
    let bound = replica.sign_in(&deployment.bob, Vec::new()).await;

    deployment.configure(&CONFIG.replace("subject-of-ALICE", "another-subject"));
    let restarted = deployment.start();

    assert!(!restarted.authenticates(&unbound).await);
    assert!(restarted.authenticates(&bound).await);
}

#[tokio::test]
async fn a_stored_session_is_read_back_as_the_config_still_backs_it() {
    let deployment = Deployment::new().await;
    let providers = deployment.start().state.inner.config.identity.auth.oidc.clone();
    let stored = |provider: &str, user_id: &str, teams: &str| StoredSession {
        key: "key".to_string(),
        user_id: user_id.to_string(),
        provider: provider.to_string(),
        subject: format!("subject-of-{}", deployment.alice),
        expires_at: 2,
        writes_until: 1,
        teams: teams.to_string(),
    };
    let alice = deployment.alice.as_str();
    let teams = r#"[["eng","platform"],["eng","removed"],["ops","platform"]]"#;

    let record = session_record(&providers, stored("company", alice, teams)).unwrap();
    assert_eq!(record.user.teams, [grant("eng", "platform")], "only the grants still made");
    assert_eq!(record.user.binding.unwrap().provider, "company");

    assert!(session_record(&providers, stored("removed-provider", alice, "[]")).is_none());
    assert!(session_record(&providers, stored("company", &deployment.bob, "[]")).is_none());
    assert!(session_record(&providers, stored("company", alice, "{}")).is_none());
    assert!(session_record(&providers, stored("company", alice, "")).is_none());
}
