use std::future::pending;

use tokio::{
    io::AsyncReadExt as _,
    net::TcpListener,
};

use super::{
    AuthState,
    Body,
    Duration,
    Request,
    ServiceExt,
    StatusCode,
    TempDir,
    config_for,
    drain_resolve_response,
    json,
    router_with_auth,
};
use crate::tokens::issue_token;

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

#[tokio::test]
async fn request_timeout_continues_to_bound_streaming_resolve_after_headers() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let upstream = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut scratch = [0u8; 256];
                let _ = socket.read(&mut scratch).await;
                pending::<()>().await;
            });
        }
    });

    let tmp = TempDir::new().unwrap();
    let auth = AuthState::in_memory();
    let token = issue_token(&auth, "caller").await;
    let mut config = config_for(&origin, tmp.path().to_path_buf());
    config.http.request_timeout = Some(Duration::from_millis(1000));
    let app = router_with_auth(config, auth);
    let resolve = |dependencies: serde_json::Value| {
        let body = json!({
            "dependencies": dependencies,
            "registry": format!("{origin}/"),
            "trustLockfile": true,
            "preferFrozenLockfile": false,
        });
        app.clone()
            .oneshot(
                Request::post("/-/pnpr/v0/resolve")
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::from(serde_json::to_vec(&body).unwrap()))
                    .unwrap(),
            )
    };

    // The first resolve builds the resolver engine inside the request's
    // timeout. A slow runner can spend the whole timeout there and answer 504
    // before any header, which is not the case under test. The build is
    // synchronous, so it completes even when this warmup itself times out.
    let (warmup_status, warmup_body) =
        drain_resolve_response(resolve(json!({})).await.unwrap()).await;
    assert!(
        [StatusCode::OK, StatusCode::GATEWAY_TIMEOUT].contains(&warmup_status),
        "{warmup_status}: {}",
        String::from_utf8_lossy(&warmup_body),
    );

    let response = resolve(json!({ "stalled-pkg": "1.0.0" })).await.unwrap();

    let (status, body) =
        tokio::time::timeout(Duration::from_secs(5), drain_resolve_response(response))
            .await
            .expect("requestTimeout must stop streaming resolve even after 200 headers are sent");

    assert_eq!(status, StatusCode::OK);
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains(r#""code":"ERR_PNPR_RESOLVE_TIMEOUT""#), "unexpected body: {text}");

    upstream.abort();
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
