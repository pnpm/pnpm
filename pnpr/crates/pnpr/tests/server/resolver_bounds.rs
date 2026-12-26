use super::{
    config_for,
    drain_resolve_response,
};
use crate::tokens::issue_token;
use axum::{
    body::Body,
    http::{
        Request,
        StatusCode,
    },
};
use pnpr::{
    AuthState,
    router_with_auth,
};
use serde_json::json;
use std::{
    future::pending,
    time::Duration,
};
use tempfile::TempDir;
use tokio::{
    io::AsyncReadExt as _,
    net::TcpListener,
};
use tower::ServiceExt;

/// `/-/pnpr/v0/resolve` and `/-/pnpr/v0/verify-lockfile` cap request bodies
/// at 32 MiB instead of inheriting the server's 100 MiB publish limit.
#[tokio::test]
async fn resolver_routes_reject_bodies_over_route_limit_with_413() {
    let tmp = TempDir::new().unwrap();
    let auth = AuthState::in_memory();
    let token = issue_token(&auth, "caller").await;
    let app = router_with_auth(config_for("http://127.0.0.1:1", tmp.path().to_path_buf()), auth);

    let oversized = vec![b' '; 32 * 1024 * 1024 + 1];
    for route in ["/-/pnpr/v0/resolve", "/-/pnpr/v0/verify-lockfile"] {
        let response = app
            .clone()
            .oneshot(
                Request::post(route)
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::from(oversized.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE, "{route}");
    }
}

/// The clock is held still until the resolve waits on the stalled upstream, so
/// the time spent before the 200 headers cannot use up `requestTimeout`.
#[tokio::test(start_paused = true)]
async fn request_timeout_continues_to_bound_streaming_resolve_after_headers() {
    const REQUEST_TIMEOUT: Duration = Duration::from_secs(1);

    let (release_clock, clock_hold) = hold_paused_clock();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let (stalled_tx, mut stalled_rx) = tokio::sync::mpsc::unbounded_channel();
    let upstream = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let stalled_tx = stalled_tx.clone();
            tokio::spawn(async move {
                let mut scratch = [0u8; 256];
                let _ = socket.read(&mut scratch).await;
                let _ = stalled_tx.send(());
                pending::<()>().await;
            });
        }
    });

    let tmp = TempDir::new().unwrap();
    let auth = AuthState::in_memory();
    let token = issue_token(&auth, "caller").await;
    let mut config = config_for(&origin, tmp.path().to_path_buf());
    config.http.request_timeout = Some(REQUEST_TIMEOUT);
    let app = router_with_auth(config, auth);

    let body = json!({
        "dependencies": { "stalled-pkg": "1.0.0" },
        "registry": format!("{origin}/"),
        "trustLockfile": true,
        "preferFrozenLockfile": false,
    });
    let response = app
        .oneshot(
            Request::post("/-/pnpr/v0/resolve")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::from(serde_json::to_vec(&body).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let drained = tokio::time::timeout(Duration::from_secs(5), drain_resolve_response(response));
    let mut drained = std::pin::pin!(drained);
    let mut clock_hold = clock_hold;
    tokio::select! {
        biased;
        _ = stalled_rx.recv() => {}
        early = &mut drained => {
            let body = early.map(|(_, body)| String::from_utf8_lossy(&body).into_owned());
            panic!("the resolve ended before it stalled on the upstream: {body:?}");
        }
        _ = &mut clock_hold => panic!("the resolve did not stall on the upstream within the clock hold"),
    }
    drop(release_clock);
    clock_hold.await.unwrap();
    let (_, body) = tokio::select! {
        drained = drained => drained
            .expect("requestTimeout must stop streaming resolve even after 200 headers are sent"),
        never = run_paused_clock() => never,
    };

    let text = String::from_utf8_lossy(&body);
    assert!(text.contains(r#""code":"ERR_PNPR_RESOLVE_TIMEOUT""#), "unexpected body: {text}");

    upstream.abort();
}

/// Keep tokio from auto-advancing paused time until the returned sender drops,
/// or for at most 30 seconds of wall-clock time. A running blocking task
/// inhibits auto-advance, and the wall-clock limit bounds a wait that no
/// paused timer can.
fn hold_paused_clock() -> (std::sync::mpsc::Sender<()>, tokio::task::JoinHandle<()>) {
    let (release, released) = std::sync::mpsc::channel::<()>();
    let hold = tokio::task::spawn_blocking(move || {
        let _ = released.recv_timeout(std::time::Duration::from_secs(30));
    });
    (release, hold)
}

/// Advance paused time in steps forever. Auto-advance cannot be relied on
/// here: the resolve keeps its own blocking task running.
async fn run_paused_clock() -> ! {
    loop {
        tokio::time::advance(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn request_timeout_before_headers_returns_resolve_timeout_code_on_resolver_routes() {
    let tmp = TempDir::new().unwrap();
    let auth = AuthState::in_memory();
    let token = issue_token(&auth, "caller").await;
    let mut config = config_for("http://127.0.0.1:1", tmp.path().to_path_buf());
    config.http.request_timeout = Some(Duration::from_millis(50));
    let app = router_with_auth(config, auth);

    for route in ["/-/pnpr/v0/resolve", "/-/pnpr/v0/verify-lockfile"] {
        let slow_body = Body::from_stream(futures_util::stream::once(async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            Ok::<axum::body::Bytes, std::convert::Infallible>(axum::body::Bytes::from("{}"))
        }));
        let response = app
            .clone()
            .oneshot(
                Request::post(route)
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {token}"))
                    .body(slow_body)
                    .unwrap(),
            )
            .await
            .unwrap();
        let (status, body) = drain_resolve_response(response).await;
        assert_eq!(status, StatusCode::GATEWAY_TIMEOUT, "{route}");
        let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(parsed["code"], "ERR_PNPR_RESOLVE_TIMEOUT", "{route}: {parsed}");
    }
}
