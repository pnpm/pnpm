use reqwest::header::{
    HeaderMap,
    HeaderValue,
};

#[cfg(test)]
mod tests;

/// The `npm-notice` values of `headers`, in the order received: text the
/// registry asks its client to show the user, such as the code a web login
/// asks for. It is registry-controlled, so sanitize it before printing.
/// Non-UTF-8 bytes are decoded lossily, so a malformed notice cannot fail a
/// request.
#[must_use]
pub fn npm_notices(headers: &HeaderMap) -> Vec<String> {
    headers
        .get_all("npm-notice")
        .iter()
        .map(HeaderValue::as_bytes)
        .map(String::from_utf8_lossy)
        .map(std::borrow::Cow::into_owned)
        .collect()
}
