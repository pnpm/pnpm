use std::{
    collections::{
        HashMap,
        HashSet,
    },
    io,
    str,
};

use super::MAX_SAFE_INTEGER;
use crate::{
    other,
    pax::{
        PAX_GID,
        PAX_LINKPATH,
        PAX_PATH,
        PAX_SCHILYXATTR,
        PAX_SIZE,
        PAX_UID,
    },
};

/// Validated PAX records in archive order, with the fields used during extraction.
#[derive(Default)]
pub(crate) struct PaxHeader {
    pub records: Vec<u8>,
    pub path: Option<Vec<u8>>,
    pub link_path: Option<Vec<u8>>,
    pub size: Option<u64>,
    pub uid: Option<u64>,
    pub gid: Option<u64>,
    pub header_keys: HashSet<&'static str>,
}

impl PaxHeader {
    pub(crate) fn parse(
        payload: &[u8],
        global: bool,
        read_like_node_tar: bool,
    ) -> io::Result<Self> {
        let mut records = Vec::new();
        let mut last_index = HashMap::new();
        let mut rest = payload;
        while !rest.is_empty() {
            let (key, value, len) = parse_pax_record(rest)?;
            let (record, tail) = rest.split_at(len);
            rest = tail;
            let text = pax_text(value);
            if read_like_node_tar
                && key.starts_with(PAX_SCHILYXATTR)
                && !value.contains(&b'\n')
                && (text.is_err() || value.contains(&0))
            {
                // npm does not restore filesystem extended attributes.
                if let Some(index) = last_index.remove(key) {
                    records[index] = None;
                }
                continue;
            }
            let value = text?;
            if value.contains('\n') {
                if read_like_node_tar && ignored_multiline_metadata(key, value) {
                    continue;
                }
                return Err(malformed_pax_record());
            }
            if let Some(index) = last_index.insert(key, records.len()) {
                if !read_like_node_tar {
                    return Err(other(&format!(
                        "PAX extended header sets `{}` more than once",
                        key
                    )));
                }
                records[index] = None;
            }
            records.push(Some((key, value, record)));
        }
        let mut header = Self::default();
        for (key, value, record) in records.into_iter().flatten() {
            header.apply(key, value, global)?;
            header.records.extend_from_slice(record);
        }
        Ok(header)
    }

    fn apply(&mut self, key: &str, value: &str, global: bool) -> io::Result<()> {
        if value.contains('\0') {
            return Err(other("PAX extended header value contains a NUL byte"));
        }
        if global && [PAX_SIZE, PAX_PATH, PAX_LINKPATH].contains(&key) {
            return Err(other(&format!("global PAX extended header sets `{}`", key)));
        }
        match key {
            PAX_PATH => self.path = Some(value.as_bytes().to_vec()),
            PAX_LINKPATH => self.link_path = Some(value.as_bytes().to_vec()),
            PAX_SIZE => self.size = Some(parse_pax_size(value)?),
            PAX_UID => self.uid = value.parse().ok(),
            PAX_GID => self.gid = value.parse().ok(),
            _ => {}
        }
        if let Some(field) = ["mode", "uid", "gid", "size", "mtime", "atime", "ctime"]
            .into_iter()
            .find(|field| *field == key)
        {
            self.header_keys.insert(field);
        }
        Ok(())
    }
}

fn malformed_pax_record() -> io::Error {
    other("malformed PAX extended header record")
}

fn pax_text(bytes: &[u8]) -> io::Result<&str> {
    str::from_utf8(bytes).map_err(|_| other("PAX extended header is not UTF-8"))
}

/// A leading zero changes where node-tar looks for the key.
fn parse_pax_record(payload: &[u8]) -> io::Result<(&str, &[u8], usize)> {
    let space = payload
        .iter()
        .position(|byte| *byte == b' ')
        .ok_or_else(malformed_pax_record)?;
    let digits = &payload[..space];
    if digits.starts_with(b"0") || !digits.iter().all(u8::is_ascii_digit) {
        return Err(malformed_pax_record());
    }
    let len = pax_text(digits)?.parse().map_err(|_| malformed_pax_record())?;
    let record = payload
        .get(space + 1..len)
        .ok_or_else(malformed_pax_record)?;
    let fields = record.strip_suffix(b"\n").ok_or_else(malformed_pax_record)?;
    let equals = fields
        .iter()
        .position(|byte| *byte == b'=')
        .ok_or_else(malformed_pax_record)?;
    let key = pax_text(&fields[..equals])?;
    if key.is_empty() || key.contains('\n') {
        return Err(malformed_pax_record());
    }
    Ok((key, &fields[equals + 1..], len))
}

/// node-tar reads physical lines. The first line is shorter than the declared
/// record length. Skip the record only if no continuation can start with a
/// decimal length after JavaScript whitespace and an optional sign.
fn ignored_multiline_metadata(key: &str, value: &str) -> bool {
    key.starts_with("NODETAR.package.")
        && !value.contains('\0')
        && value
            .split('\n')
            .skip(1)
            .all(|line| {
                let line =
                    line.trim_start_matches(|ch: char| ch.is_whitespace() || ch == '\u{feff}');
                let digits = line
                    .strip_prefix(['+', '-'])
                    .unwrap_or(line);
                !digits.starts_with(|ch: char| ch.is_ascii_digit())
            })
}

fn parse_pax_size(value: &str) -> io::Result<u64> {
    let invalid = || other(&format!("PAX extended header has an invalid size `{}`", value));
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid());
    }
    value
        .parse::<u64>()
        .ok()
        .filter(|size| *size <= MAX_SAFE_INTEGER)
        .ok_or_else(invalid)
}
