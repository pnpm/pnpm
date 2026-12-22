use super::{
    super::{
        LoginReturn,
        OidcState,
        rejected,
    },
    config,
    groups,
    mock_provider,
};
use jiff::Timestamp;
use pnpr_config::oidc::OidcLogin;
use std::collections::HashMap;
use url::Url;

#[tokio::test]
async fn browser_login_binds_verified_subjects_through_scim() {
    let (provider, task) = mock_provider().await;
    let mut config = config(&provider.issuer);
    let subject = config.workloads.remove(0).identity.subject;
    config.login = Some(OidcLogin {
        scim: true,
        client_secret: Some("secret".to_string().into()),
        users: vec![],
        groups: Some(groups(&[("platform-eng", "platform")])),
        session_lifetime: OidcLogin::DEFAULT_SESSION_LIFETIME,
    });
    let state = OidcState::new(&[config], "https://registry.example").unwrap();
    for resolves in [true, false] {
        let start = state.start("example", LoginReturn::Token).await.unwrap();
        let query: HashMap<_, _> = Url::parse(&start.url)
            .unwrap()
            .query_pairs()
            .into_owned()
            .collect();
        *provider.nonce.lock().unwrap() = Some(query["nonce"].clone());
        *provider.challenge.lock().unwrap() = Some(query["code_challenge"].clone());
        let session =
            state.finish("example", &start.state, &start.browser_secret, "code", |verified| {
                assert_eq!(verified, subject);
                resolves.then_some("scim-account".to_string()).ok_or_else(rejected)
            })
            .await;
        if resolves {
            let user = session.unwrap().record.user;
            assert_eq!(user.user_id, "scim-account");
            assert_eq!(user.teams[0].team_id, "platform");
            let binding = user.binding.unwrap();
            assert_eq!((binding.subject, binding.through_scim), (subject.clone(), true));
        } else {
            assert!(session.is_err());
        }
    }
    let start = state.start("example", LoginReturn::Token).await.unwrap();
    let query: HashMap<_, _> = Url::parse(&start.url)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect();
    *provider.nonce.lock().unwrap() = Some("wrong-nonce".to_string());
    *provider.challenge.lock().unwrap() = Some(query["code_challenge"].clone());
    assert!(
        state
            .finish(
                "example",
                &start.state,
                &start.browser_secret,
                "code",
                |_| -> pnpr_error::Result<String> {
                    panic!("unverified claims must not reach SCIM binding")
                }
            )
            .await
            .is_err(),
    );
    task.abort();
}

#[test]
fn scim_and_static_login_bindings_are_mutually_exclusive() {
    let mut config = config("https://identity.example");
    config.login = Some(OidcLogin {
        scim: true,
        client_secret: None,
        users: vec![config.workloads.remove(0).identity],
        groups: None,
        session_lifetime: OidcLogin::DEFAULT_SESSION_LIFETIME,
    });
    assert!(OidcState::new(&[config], "https://registry.example").is_err());
}

#[tokio::test]
async fn browser_login_uses_pkce_nonce_cookie_binding_and_single_use_state() {
    let (provider, task) = mock_provider().await;
    let mut config = config(&provider.issuer);
    config.login = Some(OidcLogin {
        scim: false,
        client_secret: Some("secret".to_string().into()),
        users: vec![config.workloads.remove(0).identity],
        groups: Some(groups(&[("platform-eng", "platform"), ("finance", "finance")])),
        session_lifetime: OidcLogin::DEFAULT_SESSION_LIFETIME,
    });
    let state = OidcState::new(&[config], "https://registry.example").unwrap();
    let start = state.start("example", LoginReturn::Token).await.unwrap();
    let url = Url::parse(&start.url).unwrap();
    let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(query["response_type"], "code");
    assert_eq!(query["code_challenge_method"], "S256");
    assert_eq!(query["redirect_uri"], "https://registry.example/-/oidc/example/callback");
    *provider.nonce.lock().unwrap() = Some(query["nonce"].clone());
    *provider.challenge.lock().unwrap() = Some(query["code_challenge"].clone());
    let session = state
        .finish("example", &start.state, &start.browser_secret, "code", |_| {
            Err::<String, _>(rejected())
        })
        .await
        .unwrap();
    assert!(state.session(&session.token).is_err(), "not held until the store accepts it");
    state.admit_session(session.record.clone(), 1);
    let user = state
        .session(&session.token)
        .unwrap()
        .unwrap();
    assert_eq!(user.user_id, "ci");
    let binding = user.binding.as_ref().unwrap();
    assert_eq!((binding.provider.as_str(), binding.through_scim), ("example", false));
    let teams: Vec<&str> = user.teams
        .iter()
        .map(|grant| grant.team_id.as_str())
        .collect();
    assert_eq!(teams, ["platform"]);
    let now = Timestamp::now().as_second();
    let limits = state.session_limits(&session.token).unwrap();
    assert!(limits.writes_until.unwrap() <= now + 300, "the ID token's expiry bounds writes");
    assert_eq!(limits.expires, session.expires);
    assert!(session.expires > now + 29 * 24 * 3600, "the default lifetime bounds reads");
    assert_eq!(session.returns_to, LoginReturn::Token);
    assert!(
        state
            .finish("example", &start.state, &start.browser_secret, "code", |_| Err::<String, _>(
                rejected()
            ))
            .await
            .is_err(),
    );
    state.end_stored_sessions(std::slice::from_ref(&session.record.key), 2);
    assert!(state.session(&session.token).is_err());
    let start = state.start("example", LoginReturn::Ui).await.unwrap();
    assert!(
        state
            .finish("example", &start.state, "other-browser", "code", |_| Err::<String, _>(
                rejected()
            ))
            .await
            .is_err(),
    );
    let query: HashMap<_, _> = Url::parse(&start.url)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect();
    *provider.nonce.lock().unwrap() = Some(query["nonce"].clone());
    *provider.challenge.lock().unwrap() = Some(query["code_challenge"].clone());
    let session = state
        .finish("example", &start.state, &start.browser_secret, "code", |_| {
            Err::<String, _>(rejected())
        })
        .await
        .unwrap();
    assert_eq!(session.returns_to, LoginReturn::Ui);
    task.abort();
}

#[tokio::test]
async fn scim_login_rejects_workload_subjects_before_directory_lookup() {
    let (provider, task) = mock_provider().await;
    let mut config = config(&provider.issuer);
    config.login = Some(OidcLogin {
        scim: true,
        client_secret: Some("secret".to_string().into()),
        users: vec![],
        groups: None,
        session_lifetime: OidcLogin::DEFAULT_SESSION_LIFETIME,
    });
    let state = OidcState::new(&[config], "https://registry.example").unwrap();
    let start = state.start("example", LoginReturn::Token).await.unwrap();
    let query: HashMap<_, _> = Url::parse(&start.url)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect();
    *provider.nonce.lock().unwrap() = Some(query["nonce"].clone());
    *provider.challenge.lock().unwrap() = Some(query["code_challenge"].clone());
    assert!(
        state
            .finish(
                "example",
                &start.state,
                &start.browser_secret,
                "code",
                |_| -> pnpr_error::Result<String> {
                    panic!("workload subjects must not reach SCIM binding")
                }
            )
            .await
            .is_err(),
    );
    task.abort();
}
