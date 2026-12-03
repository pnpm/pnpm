use reqwest::header::{
    HeaderMap,
    HeaderValue,
};

use super::npm_notices;

#[test]
fn reads_every_notice_in_order_and_decodes_lossily() {
    let mut headers = HeaderMap::new();
    headers.append("npm-notice", HeaderValue::from_static("Enter the code ABCD-EFGH"));
    headers.append("npm-notice", HeaderValue::from_bytes(b"code \xff").unwrap());
    headers.append("x-other", HeaderValue::from_static("ignored"));
    assert_eq!(npm_notices(&headers), ["Enter the code ABCD-EFGH", "code �"]);
    assert!(npm_notices(&HeaderMap::new()).is_empty());
}
