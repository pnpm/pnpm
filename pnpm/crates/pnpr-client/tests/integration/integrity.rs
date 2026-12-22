use base64::{
    Engine as _,
    engine::general_purpose::STANDARD as BASE64,
};
use pnpm_pnpr_client::{
    ArtifactBlobRequest,
    OwnerScope,
    PnprClient,
    PnprClientError,
};
use sha2::{
    Digest as _,
    Sha512,
};

#[tokio::test]
async fn artifact_blob_download_rejects_bytes_that_do_not_match_the_integrity() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", mockito::Matcher::Regex("^/-/pnpr/v0/artifacts/blobs/acme/sha512-".into()))
        .with_status(200)
        .with_body("poisoned blob")
        .create_async()
        .await;
    let integrity = format!("sha512-{}", BASE64.encode(Sha512::digest(b"expected blob")));

    let error = PnprClient::new(server.url())
        .download_artifact_blob(
            &ArtifactBlobRequest { owner: OwnerScope::organization("acme"), integrity },
            b"expected blob".len() as u64,
            None,
        )
        .await
        .expect_err("a corrupt artifact blob must be rejected");

    assert!(matches!(error, PnprClientError::Protocol(_)), "got: {error}");
    mock.assert_async().await;
}
