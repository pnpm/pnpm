use crate::server::{
    conditional_requests::is_not_modified,
    ecosystem::sha256_hex,
    not_found,
};
use axum::{
    body::Body,
    http::{
        HeaderMap,
        StatusCode,
        header,
    },
    response::Response,
};
use pnpr_maven::{
    ArtifactDigests,
    ChecksumAlgorithm,
};
use pnpr_storage::publish::now_iso;

const XML_SANDBOX_CSP: &str = "default-src 'none'; sandbox";

pub(super) fn not_modified_with_etag(etag: &str) -> Response {
    Response::builder()
        .status(StatusCode::NOT_MODIFIED)
        .header(header::ETAG, etag)
        .body(Body::empty())
        .expect("static-shape response always builds")
}

pub(in crate::server::maven) fn apply_artifact_download_headers(
    response: &mut Response,
    filename: &str,
    etag: &str,
) {
    if !response.status().is_success() {
        return;
    }
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static(content_type_for_filename(filename)),
    );
    headers.insert(header::CONTENT_DISPOSITION, header::HeaderValue::from_static("attachment"));
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        header::HeaderValue::from_static(XML_SANDBOX_CSP),
    );
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, header::HeaderValue::from_static("nosniff"));
    if let Ok(value) = header::HeaderValue::from_str(etag) {
        headers.insert(header::ETAG, value);
    }
}

pub(in crate::server::maven) fn xml_or_checksum_response(
    xml_bytes: &[u8],
    checksum: Option<ChecksumAlgorithm>,
    headers: &HeaderMap,
) -> Response {
    if let Some(alg) = checksum {
        let digests = ArtifactDigests::compute_all(xml_bytes);
        let Some(hex) = digests.get(alg) else {
            return not_found();
        };
        return etag_text_response(hex.as_bytes(), "text/plain; charset=utf-8", headers);
    }
    let mut response = etag_text_response(xml_bytes, "application/xml; charset=utf-8", headers);
    if response.status().is_success() {
        response
            .headers_mut()
            .insert(
                header::CONTENT_SECURITY_POLICY,
                header::HeaderValue::from_static(XML_SANDBOX_CSP),
            );
        response
            .headers_mut()
            .insert(header::X_CONTENT_TYPE_OPTIONS, header::HeaderValue::from_static("nosniff"));
    }
    response
}

pub(super) fn etag_text_response(
    bytes: &[u8],
    content_type: &'static str,
    headers: &HeaderMap,
) -> Response {
    let etag = format!(r#""{}""#, sha256_hex(bytes));
    if is_not_modified(headers, &etag, None) {
        return not_modified_with_etag(&etag);
    }
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::ETAG, etag)
        .body(Body::from(bytes.to_vec()))
        .expect("static-shape response always builds")
}

pub(in crate::server::maven) fn apply_head(
    mut response: Response,
    method: super::ReadMethod,
) -> Response {
    match method {
        super::ReadMethod::Head => *response.body_mut() = Body::empty(),
        super::ReadMethod::Get => {}
    }
    response
}

pub(in crate::server::maven) fn content_type_for_filename(filename: &str) -> &'static str {
    if filename.ends_with(".pom") || filename.ends_with(".xml") {
        "application/xml; charset=utf-8"
    } else if filename.ends_with(".module") || filename.ends_with(".json") {
        "application/json; charset=utf-8"
    } else if filename.ends_with(".asc") {
        "text/plain; charset=utf-8"
    } else if filename.ends_with(".jar") || filename.ends_with(".war") || filename.ends_with(".ear")
    {
        "application/java-archive"
    } else {
        "application/octet-stream"
    }
}

pub(in crate::server::maven) fn maven_timestamp_now() -> String {
    now_iso()
        .chars()
        .filter(char::is_ascii_digit)
        .take(14)
        .collect()
}
