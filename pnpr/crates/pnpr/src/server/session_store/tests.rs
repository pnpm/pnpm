use super::{
    CAPS,
    SessionState,
    admit_session,
    end_account_sessions,
    reload_sessions,
    renew_session,
    still_bound,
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
        OidcState,
        SessionBinding,
        SessionRecord,
        SessionUser,
    },
};
use pnpr_config::oidc::OidcTeamGrant;
use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{
            AtomicUsize,
            Ordering,
        },
    },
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

const HOUR: i64 = 3600;

fn grant(group: &str, team_id: &str) -> OidcTeamGrant {
    OidcTeamGrant { group: group.to_string(), team_id: team_id.to_string() }
}

/// A session of `user_id` and its token. It expires in `lifetime` seconds
/// and writes for ten minutes.
fn session(user_id: &str, lifetime: i64) -> (String, SessionRecord) {
    static ISSUED: AtomicUsize = AtomicUsize::new(0);
    let token = format!("pnpr_oidc_test-{}", ISSUED.fetch_add(1, Ordering::Relaxed));
    let now = jiff::Timestamp::now().as_second();
    let binding = SessionBinding {
        provider: "company".to_string(),
        subject: format!("subject-of-{user_id}"),
        through_scim: false,
    };
    let record = SessionRecord {
        key: OidcState::session_key(&token),
        user: SessionUser {
            user_id: user_id.to_string(),
            teams: Vec::new(),
            binding: Some(binding),
        },
        expires: now + lifetime,
        writes_until: now + 600,
    };
    (token, record)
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

    /// Sign `user_id` in here. Returns the session's token.
    async fn sign_in(&self, user_id: &str) -> String {
        let (token, record) = session(user_id, HOUR);
        admit_session(&self.state, record, None).await.unwrap();
        token
    }

    /// [`Self::sign_in`] with a session that can only read.
    async fn sign_in_past_the_write_window(&self, user_id: &str) -> String {
        let (token, mut record) = session(user_id, HOUR);
        record.writes_until = jiff::Timestamp::now().as_second() - 1;
        admit_session(&self.state, record, None).await.unwrap();
        token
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
    let (token, mut record) = session(&deployment.alice, HOUR);
    record.user.teams = vec![grant("eng", "platform")];
    admit_session(&deployment.start().state, record, None).await.unwrap();

    let restarted = deployment.start();

    assert!(restarted.authenticates(&token).await);
    assert!(restarted.can_write(&token));
    let oidc = &restarted.state.inner.identity.oidc;
    let user = oidc.session(&token).unwrap().unwrap();
    assert_eq!(user.teams, [grant("eng", "platform")]);
}

#[tokio::test]
async fn a_renewal_and_its_spent_proof_outlive_the_process() {
    let deployment = Deployment::new().await;
    let replica = deployment.start();
    let session = replica.sign_in_past_the_write_window(&deployment.alice).await;
    let proof = replica.sign_in(&deployment.alice).await;
    assert!(!replica.can_write(&session));

    let renewed = renew_session(&replica.state, &session, &proof).await.unwrap();
    assert_eq!(renewed.as_deref(), Some(deployment.alice.as_str()));
    assert!(replica.can_write(&session));
    assert!(!replica.authenticates(&proof).await, "the proof is spent here at once");

    let restarted = deployment.start();
    assert!(restarted.authenticates(&session).await);
    assert!(restarted.can_write(&session));
    assert!(!restarted.authenticates(&proof).await);
}

/// A replica that has not reloaded yet still holds what another one ended or
/// spent. The database refuses what depends on it.
#[tokio::test]
async fn a_replica_that_has_not_reloaded_cannot_renew_what_another_ended_or_spent() {
    let deployment = Deployment::new().await;
    let (first, stale) = (deployment.start(), deployment.start());
    let ended = first.sign_in_past_the_write_window(&deployment.alice).await;
    let ended_proof = first.sign_in(&deployment.alice).await;
    let session = first.sign_in_past_the_write_window(&deployment.bob).await;
    let other_session = first.sign_in_past_the_write_window(&deployment.bob).await;
    let proof = first.sign_in(&deployment.bob).await;
    assert!(reload_sessions(&stale.state).await);

    end_account_sessions(&first.state, &deployment.alice).await.unwrap();
    let renewed = renew_session(&stale.state, &ended, &ended_proof).await.unwrap();
    assert_eq!(renewed, None, "the account's sessions were ended");

    let renewed = renew_session(&first.state, &session, &proof).await.unwrap();
    assert!(renewed.is_some());
    let renewed = renew_session(&stale.state, &other_session, &proof).await.unwrap();
    assert_eq!(renewed, None, "the proof was spent on the other replica");

    let restarted = deployment.start();
    assert!(!restarted.authenticates(&ended).await);
    assert!(restarted.can_write(&session));
    assert!(!restarted.can_write(&other_session));
}

/// A proof stored before a restart may carry a team grant the config no
/// longer makes. The session it renews must not get it back.
#[tokio::test]
async fn a_renewal_takes_only_the_team_grants_the_config_still_makes() {
    let deployment = Deployment::new().await;
    let before = deployment.start();
    let session = before.sign_in_past_the_write_window(&deployment.alice).await;
    let (proof, mut record) = super::tests::session(&deployment.alice, HOUR);
    record.user.teams = vec![grant("eng", "platform")];
    admit_session(&before.state, record, None).await.unwrap();

    deployment.configure(&CONFIG.replace("teamId: platform", "teamId: another-team"));
    let restarted = deployment.start();
    let renewed = renew_session(&restarted.state, &session, &proof).await.unwrap();

    assert!(renewed.is_some());
    assert!(restarted.can_write(&session));
    let oidc = &restarted.state.inner.identity.oidc;
    let user = oidc.session(&session).unwrap().unwrap();
    assert!(user.teams.is_empty(), "{:?}", user.teams);
}

#[tokio::test]
async fn a_sign_in_past_the_account_cap_ends_the_session_that_expires_first() {
    let deployment = Deployment::new().await;
    let (first, second) = (deployment.start(), deployment.start());
    let (earliest, record) = session(&deployment.alice, HOUR);
    admit_session(&first.state, record, None).await.unwrap();
    // The cap holds across replicas: the two fill it between them.
    for index in 1..CAPS.per_account {
        let replica = if index % 2 == 0 { &first } else { &second };
        let (_, record) = session(&deployment.alice, 2 * HOUR);
        admit_session(&replica.state, record, None).await.unwrap();
    }
    assert!(first.authenticates(&earliest).await);

    let newest = first.sign_in(&deployment.alice).await;

    assert!(!first.authenticates(&earliest).await, "ended here at once");
    assert!(first.authenticates(&newest).await);
    assert!(!deployment.start().authenticates(&earliest).await);
}

#[tokio::test]
async fn a_sign_out_reaches_the_other_replicas() {
    let deployment = Deployment::new().await;
    let (first, second) = (deployment.start(), deployment.start());
    let session = first.sign_in(&deployment.alice).await;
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
    let session = first.sign_in(&deployment.alice).await;
    let kept = first.sign_in(&deployment.bob).await;

    // The second replica has not read the session yet.
    end_account_sessions(&second.state, &deployment.alice).await.unwrap();

    assert!(reload_sessions(&first.state).await);
    assert!(!first.authenticates(&session).await);
    assert!(first.authenticates(&kept).await);
}

#[tokio::test]
async fn a_restart_ends_a_session_whose_binding_left_the_config() {
    let deployment = Deployment::new().await;
    let replica = deployment.start();
    let unbound = replica.sign_in(&deployment.alice).await;
    let bound = replica.sign_in(&deployment.bob).await;

    deployment.configure(&CONFIG.replace("subject-of-ALICE", "another-subject"));
    let restarted = deployment.start();

    assert!(!restarted.authenticates(&unbound).await);
    assert!(restarted.authenticates(&bound).await);
}

#[tokio::test]
async fn a_stored_session_is_held_as_far_as_the_config_still_backs_it() {
    let deployment = Deployment::new().await;
    let providers = deployment.start().state.inner.config.identity.auth.oidc.clone();
    let alice = deployment.alice.as_str();
    let bound_as = |user_id: &str, change: fn(&mut SessionBinding)| {
        let (_, mut record) = session(alice, HOUR);
        record.user.user_id = user_id.to_string();
        change(record.user.binding.as_mut().unwrap());
        still_bound(&providers, record)
    };

    let (_, mut record) = session(alice, HOUR);
    record.user.teams =
        vec![grant("eng", "platform"), grant("eng", "gone"), grant("ops", "platform")];
    let held = still_bound(&providers, record).unwrap();
    assert_eq!(held.user.teams, [grant("eng", "platform")], "only the grants still made");

    assert!(bound_as(alice, |_| {}).is_some());
    assert!(bound_as(&deployment.bob, |_| {}).is_none(), "the subject binds another account");
    assert!(bound_as(alice, |binding| binding.provider = "gone".to_string()).is_none());
    assert!(bound_as(alice, |binding| binding.subject = "gone".to_string()).is_none());
    let through_scim = bound_as(alice, |binding| binding.through_scim = true);
    assert!(through_scim.is_none(), "the provider binds through `users`");
}

/// Stored sessions read before a change this replica made lack the change,
/// so applying them would undo it in memory.
#[test]
fn stored_sessions_read_before_a_change_made_here_are_not_applied() {
    let sessions = SessionState::default();
    let applied = |generation: u64| {
        let mut ran = false;
        let applied = sessions.apply_stored(generation, || ran = true);
        assert_eq!(applied, ran);
        applied
    };
    assert!(applied(3));
    assert_eq!(sessions.known(), Some(3));

    assert!(sessions.apply_change(5, || {}));

    assert!(!applied(4));
    assert_eq!(sessions.known(), Some(3), "so the next reload reads again");
    assert!(applied(5));
    assert_eq!(sessions.known(), Some(5));
}

/// Two changes to one session can reach memory in the other order than they
/// committed, and the earlier one would put back what the later one ended.
#[test]
fn a_change_that_a_later_state_overtook_is_not_applied() {
    let sessions = SessionState::default();
    let changed = |generation: u64| {
        let mut ran = false;
        let applied = sessions.apply_change(generation, || ran = true);
        assert_eq!(applied, ran);
        applied
    };
    assert!(changed(4));
    assert!(changed(6));

    assert!(!changed(5), "a later change was applied first");
    assert_eq!(sessions.known(), None, "so the stored sessions are read in full");

    assert!(sessions.apply_stored(8, || {}));
    assert!(!changed(7), "stored sessions that include it were applied first");
    assert_eq!(sessions.known(), None);
    assert!(changed(9));
}
