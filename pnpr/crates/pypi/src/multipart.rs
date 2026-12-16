//! A `multipart/form-data` reader for the legacy upload API.
//!
//! The upload body is one form with a handful of short text fields and one
//! file part, already bounded by the server's body limit and fully buffered,
//! so this reads the whole body at once rather than streaming parts.

#[cfg(test)]
pub(crate) mod tests;

use derive_more::{
    Display,
    Error,
};

/// One part of a `multipart/form-data` body, borrowing directly from the input buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormPart<'a> {
    /// The `name` of the part's `Content-Disposition`.
    pub name: &'a str,
    /// The `filename` of the part's `Content-Disposition`, for file parts.
    pub filename: Option<&'a str>,
    pub data: &'a [u8],
}

/// A body that is not well-formed `multipart/form-data`.
#[derive(Debug, Display, Error, Clone, PartialEq, Eq)]
pub enum MultipartError {
    #[display("request body must be multipart/form-data")]
    NotMultipart,
    #[display("multipart/form-data content type carries no boundary")]
    MissingBoundary,
    #[display(
        "multipart boundary must contain 1 to 70 valid ASCII characters and end without a space"
    )]
    InvalidBoundary,
    #[display("multipart body has no opening boundary")]
    MissingOpeningBoundary,
    #[display("multipart body ends without a closing boundary")]
    MissingClosingBoundary,
    #[display("multipart part has no header terminator")]
    MissingHeaderTerminator,
    #[display("multipart part headers are not valid UTF-8")]
    HeadersNotText,
    #[display("multipart part has no Content-Disposition name")]
    MissingName,
}

/// The boundary parameter of a `multipart/form-data` content type.
pub fn boundary(content_type: &str) -> Result<&str, MultipartError> {
    let mut params = content_type.split(';');
    let media_type = params.next().unwrap_or_default().trim();
    if !media_type.eq_ignore_ascii_case("multipart/form-data") {
        return Err(MultipartError::NotMultipart);
    }
    let boundary = params
        .map(str::trim)
        .filter_map(|trimmed| trimmed.split_once('='))
        .find(|(key, _)| key.trim().eq_ignore_ascii_case("boundary"))
        .map(|(_, value)| value.trim().trim_matches('"'))
        .filter(|value| !value.is_empty())
        .ok_or(MultipartError::MissingBoundary)?;
    if boundary.len() > 70
        || boundary.ends_with(' ')
        || !boundary
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"'()+_,-./:=? ".contains(&byte))
    {
        return Err(MultipartError::InvalidBoundary);
    }
    Ok(boundary)
}

/// Split a `multipart/form-data` body (RFC 7578) into its parts without copying part data.
pub fn parse_form<'a>(
    content_type: &str,
    body: &'a [u8],
) -> Result<Vec<FormPart<'a>>, MultipartError> {
    let boundary = boundary(content_type)?;
    // `\r\n--` (4 bytes) + validated ASCII boundary (1..=70 bytes).
    let mut delim_buf = [0u8; 74];
    let crlf_delim = build_crlf_delimiter(boundary, &mut delim_buf);
    let cursor = find_opening_boundary(body, &crlf_delim[2..], crlf_delim)?;
    parse_parts(body, crlf_delim, cursor)
}

fn build_crlf_delimiter<'buf>(boundary: &str, buf: &'buf mut [u8; 74]) -> &'buf [u8] {
    buf[..4].copy_from_slice(b"\r\n--");
    let crlf_len = 4 + boundary.len();
    buf[4..crlf_len].copy_from_slice(boundary.as_bytes());
    &buf[..crlf_len]
}

fn parse_parts<'a>(
    body: &'a [u8],
    crlf_delim: &[u8],
    mut cursor: usize,
) -> Result<Vec<FormPart<'a>>, MultipartError> {
    let mut parts = Vec::new();
    loop {
        let rest = &body[cursor..];
        if rest.starts_with(b"--") {
            return Ok(parts);
        }
        let rest = rest
            .strip_prefix(b"\r\n")
            .filter(|rest| !rest.is_empty())
            .ok_or(MultipartError::MissingClosingBoundary)?;
        let (headers, data_start) = split_part_headers(rest)?;
        let (name, filename) = content_disposition(headers)?;
        let data_offset = body.len() - (rest.len() - data_start);
        let next = find_boundary(&body[data_offset..], crlf_delim)
            .ok_or(MultipartError::MissingClosingBoundary)?;
        let data_end = data_offset + next;
        parts.push(FormPart { name, filename, data: &body[data_offset..data_end] });
        cursor = data_end + crlf_delim.len();
    }
}

fn find_opening_boundary(
    body: &[u8],
    bare_delim: &[u8],
    crlf_delim: &[u8],
) -> Result<usize, MultipartError> {
    if body.starts_with(bare_delim) && has_boundary_suffix(&body[bare_delim.len()..]) {
        return Ok(bare_delim.len());
    }
    let opening = find_boundary(body, crlf_delim).ok_or(MultipartError::MissingOpeningBoundary)?;
    Ok(opening + crlf_delim.len())
}

/// A part's header block, and the offset its data starts at.
fn split_part_headers(rest: &[u8]) -> Result<(&str, usize), MultipartError> {
    let header_end =
        find_subslice(rest, b"\r\n\r\n", 0).ok_or(MultipartError::MissingHeaderTerminator)?;
    let headers =
        std::str::from_utf8(&rest[..header_end]).map_err(|_| MultipartError::HeadersNotText)?;
    Ok((headers, header_end + 4))
}

fn content_disposition(headers: &str) -> Result<(&str, Option<&str>), MultipartError> {
    let disposition = headers
        .split("\r\n")
        .filter_map(|line| line.split_once(':'))
        .find(|(header, _)| header.trim().eq_ignore_ascii_case("Content-Disposition"))
        .map(|(_, value)| value)
        .ok_or(MultipartError::MissingName)?;
    let mut name = None;
    let mut filename = None;
    for param in disposition.split(';').skip(1) {
        let Some((key, value)) = param.trim().split_once('=') else { continue };
        let value = value.trim().trim_matches('"');
        match key.trim() {
            "name" => name = Some(value),
            "filename" => filename = Some(value),
            _ => {}
        }
    }
    Ok((name.ok_or(MultipartError::MissingName)?, filename))
}

fn find_boundary(haystack: &[u8], crlf_delim: &[u8]) -> Option<usize> {
    let mut offset = 0;
    while let Some(pos) = find_subslice(&haystack[offset..], crlf_delim, 2) {
        let candidate = offset + pos;
        if has_boundary_suffix(&haystack[candidate + crlf_delim.len()..]) {
            return Some(candidate);
        }
        offset = candidate + 1;
    }
    None
}

fn has_boundary_suffix(after: &[u8]) -> bool {
    after.starts_with(b"\r\n") || after.starts_with(b"--")
}

fn find_subslice(haystack: &[u8], needle: &[u8], min_trailing: usize) -> Option<usize> {
    let (&first, rest) = needle.split_first()?;
    let end = haystack
        .len()
        .checked_sub(needle.len() + min_trailing)?;
    let mut offset = 0;
    while offset <= end {
        let pos = find_byte(&haystack[offset..=end], first)?;
        let candidate = offset + pos;
        if haystack[candidate + 1..candidate + needle.len()] == *rest {
            return Some(candidate);
        }
        offset = candidate + 1;
    }
    None
}

fn find_byte(haystack: &[u8], needle: u8) -> Option<usize> {
    let mask = 0x0101_0101_0101_0101 * u64::from(needle);
    let (chunks, remainder) = haystack.as_chunks::<16>();
    let mut offset = 0;
    for chunk in chunks {
        let hit_low = swar_hit(
            [chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7]],
            mask,
        );
        let hit_high = swar_hit(
            [chunk[8], chunk[9], chunk[10], chunk[11], chunk[12], chunk[13], chunk[14], chunk[15]],
            mask,
        );
        if (hit_low | hit_high) != 0 {
            let pos = if hit_low != 0 {
                hit_low.trailing_zeros() as usize >> 3
            } else {
                8 + (hit_high.trailing_zeros() as usize >> 3)
            };
            return Some(offset + pos);
        }
        offset += 16;
    }
    remainder
        .iter()
        .position(|&byte| byte == needle)
        .map(|pos| offset + pos)
}

fn swar_hit(bytes: [u8; 8], mask: u64) -> u64 {
    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = 0x8080_8080_8080_8080;
    let xored = u64::from_le_bytes(bytes) ^ mask;
    xored.wrapping_sub(LO) & !xored & HI
}
