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
          - subject: subject-1
            userId: placeholder
";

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

    /// Sign `user_id` in here: a session in memory, written to the database.
    async fn sign_in(&self, user_id: &str, teams: Vec<OidcTeamGrant>) -> String {
        self.sign_in_with(user_id, teams, Some(600)).await
    }

    /// [`Self::sign_in`] with a session that writes for `write_window` more
    /// seconds, or only reads when that is `None`.
    async fn sign_in_with(
        &self,
        user_id: &str,
        teams: Vec<OidcTeamGrant>,
        write_window: Option<i64>,
    ) -> String {
        let now = jiff::Timestamp::now().as_second();
        let limits = SessionLimits {
            expires: now + 3600,
            writes_until: write_window.map(|window| now + window),
        };
        let user = SessionUser { user_id: user_id.to_string(), teams };
        let session = self.state.inner.identity.oidc.issue_session_for_tests(user, limits).unwrap();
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
    account: String,
}

impl Deployment {
    async fn new() -> Self {
        let directory = tempfile::TempDir::new().unwrap();
        std::fs::write(directory.path().join("config.yaml"), CONFIG).unwrap();
        let auth = AuthState::in_memory();
        let account = auth.users.provision_user("alice").await.unwrap();
        Deployment { directory, auth, account }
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
    let grant = OidcTeamGrant { group: "eng".to_string(), team_id: "platform".to_string() };
    let session = deployment
        .start()
        .sign_in(&deployment.account, vec![grant.clone()])
        .await;

    let restarted = deployment.start();

    assert!(restarted.authenticates(&session).await);
    let oidc = &restarted.state.inner.identity.oidc;
    let user = oidc.session(&session).unwrap().unwrap();
    assert_eq!(user.teams, [grant]);
    let limits = oidc.session_limits(&session).unwrap();
    assert!(limits.writes_until.is_some());
}

#[tokio::test]
async fn a_renewal_and_its_spent_proof_outlive_the_process() {
    let deployment = Deployment::new().await;
    let replica = deployment.start();
    let session = replica.sign_in_with(&deployment.account, Vec::new(), None).await;
    let proof = replica.sign_in(&deployment.account, Vec::new()).await;
    assert!(!replica.can_write(&session));

    let renewed = renew_session(&replica.state, &session, &proof).await.unwrap();
    assert_eq!(renewed.as_deref(), Some(deployment.account.as_str()));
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
    let session = first.sign_in(&deployment.account, Vec::new()).await;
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
    let other = deployment.auth.users.provision_user("bob").await.unwrap();
    let session = first.sign_in(&deployment.account, Vec::new()).await;
    let kept = first.sign_in(&other, Vec::new()).await;

    // The second replica has not read the session yet.
    end_account_sessions(&second.state, &deployment.account).await.unwrap();

    assert!(reload_sessions(&first.state).await);
    assert!(!first.authenticates(&session).await);
    assert!(first.authenticates(&kept).await);
}

#[tokio::test]
async fn a_reload_keeps_a_session_that_is_not_stored_yet() {
    let deployment = Deployment::new().await;
    let replica = deployment.start();
    let stored = replica.sign_in(&deployment.account, Vec::new()).await;
    let now = jiff::Timestamp::now().as_second();
    let limits = SessionLimits { expires: now + 3600, writes_until: Some(now + 600) };
    let user = SessionUser { user_id: deployment.account.clone(), teams: Vec::new() };
    let pending = replica.state.inner.identity.oidc.issue_session_for_tests(user, limits).unwrap();

    // Another replica's write moves the generation, so the reload replaces
    // what this one holds.
    deployment
        .start()
        .sign_in(&deployment.account, Vec::new())
        .await;
    assert!(reload_sessions(&replica.state).await);

    assert!(replica.authenticates(&stored).await);
    assert!(replica.authenticates(&pending).await);
}

#[test]
fn a_stored_session_with_unreadable_team_grants_is_left_out() {
    let stored = |teams: &str| StoredSession {
        key: "key".to_string(),
        user_id: "alice".to_string(),
        expires_at: 2,
        writes_until: 1,
        teams: teams.to_string(),
    };
    let record = session_record(stored(r#"[["eng","platform"]]"#)).unwrap();
    assert_eq!(record.user.teams[0].team_id, "platform");
    assert!(session_record(stored("{}")).is_none());
    assert!(session_record(stored("")).is_none());
}
