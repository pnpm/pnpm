//! Recording a login token in Cargo's credential file, for
//! `pnpm login --cargo-registry <name>`. Cargo reads the crates.io token from
//! `[registry]` and a named registry's token from `[registries.<name>]`. When
//! the legacy `credentials` file exists it wins over `credentials.toml`, so
//! the token is written to whichever file Cargo reads first.

use std::{
    fmt::Write as _,
    io,
    path::{
        Path,
        PathBuf,
    },
};

use super::LoginError;
use crate::logout::{
    FsReadToString,
    FsWrite,
};

/// Whether `name` is usable as a bare TOML key in `[registries.<name>]`, so
/// the header the write produces is valid and cannot nest or break out of
/// the table.
pub(super) fn is_valid_registry_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|char| char.is_ascii_alphanumeric() || matches!(char, '-' | '_'))
}

/// The credential-file table a cargo registry name maps to: `crates-io` is
/// cargo's default registry and reads `[registry]`; any other name reads
/// `[registries.<name>]`.
fn credentials_table(registry_name: &str) -> String {
    if registry_name == "crates-io" {
        "[registry]".to_string()
    } else {
        format!("[registries.{registry_name}]")
    }
}

/// `value` as a TOML basic string, escaping the characters a token may carry.
fn toml_basic_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for char in value.chars() {
        match char {
            '"' => out.push_str(r#"\""#),
            '\\' => out.push_str(r"\\"),
            '\n' => out.push_str(r"\n"),
            '\r' => out.push_str(r"\r"),
            '\t' => out.push_str(r"\t"),
            '\u{7f}' => out.push_str(r"\u007F"),
            char if (char as u32) < 0x20 => {
                let _ = write!(out, r"\u{:04X}", char as u32);
            }
            char => out.push(char),
        }
    }
    out.push('"');
    out
}

/// The key path a table-header line declares, parsed by a real TOML parser so
/// quoted segments (`["registries"."acme"]`) and trailing comments
/// (`[registries.acme] # work`) match too. `None` when `line` is not a table
/// header.
fn header_keys(line: &str) -> Option<Vec<String>> {
    let trimmed = line.trim();
    if !trimmed.starts_with('[') {
        return None;
    }
    // Appending a probe key parses the header exactly as TOML would; the
    // header's path is the nesting that holds the probe.
    let document = format!("{trimmed}\n__pnpm_probe__ = 1");
    let parsed: toml::Table = toml::from_str(&document).ok()?;
    let mut path = Vec::new();
    let mut table = &parsed;
    while !table.contains_key("__pnpm_probe__") {
        let (key, value) = table.iter().next()?;
        path.push(key.clone());
        table = value.as_table()?;
    }
    Some(path)
}

/// The key a `key = value` line assigns, parsed by a real TOML parser so
/// quoted keys (`"token" = ...`) match too. `None` for anything else.
fn assignment_key(line: &str) -> Option<String> {
    let parsed: toml::Table = toml::from_str(line).ok()?;
    parsed.keys().next().cloned()
}

/// `text` with `token` set under `table`, preserving every other line. An
/// existing `token` key in the table is replaced in place; a missing table is
/// appended. Lines are re-joined with `\n` and the result ends with one.
fn upsert_credentials_token(text: &str, table: &str, token: &str) -> String {
    let token_line = format!("token = {}", toml_basic_string(token));
    let table_keys = header_keys(table).expect("the table we write is a valid header");
    let mut lines: Vec<String> = text
        .lines()
        .map(str::to_owned)
        .collect();
    match table_position(&lines, &table_keys) {
        Some((header, section_end)) => set_token(&mut lines, header, section_end, token_line),
        None => append_table(&mut lines, table.to_owned(), token_line),
    }
    finish(&lines)
}

/// The header line declaring `table_keys` and the index of the next table
/// header after it.
fn table_position(lines: &[String], table_keys: &[String]) -> Option<(usize, usize)> {
    let header = lines
        .iter()
        .position(|line| matches!(header_keys(line), Some(ref keys) if keys == table_keys))?;
    let mut section_end = lines.len();
    for (index, line) in lines
        .iter()
        .enumerate()
        .skip(header + 1)
    {
        if header_keys(line).is_some() {
            section_end = index;
            break;
        }
    }
    Some((header, section_end))
}

/// Set `token_line` under the table spanning `header..section_end`, replacing
/// an existing `token` key in place or inserting one after the header.
fn set_token(lines: &mut Vec<String>, header: usize, section_end: usize, token_line: String) {
    for (index, line) in lines[header + 1..section_end].iter().enumerate() {
        if assignment_key(line).is_some_and(|key| key == "token") {
            lines[header + 1 + index] = token_line;
            return;
        }
    }
    lines.insert(header + 1, token_line);
}

/// Append `table` with `token_line` after everything already in `lines`.
fn append_table(lines: &mut Vec<String>, table: String, token_line: String) {
    if !lines.is_empty() {
        lines.push(String::new());
    }
    lines.push(table);
    lines.push(token_line);
}

fn finish(lines: &[String]) -> String {
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

/// Record `token` in the credential file Cargo reads first under `cargo_home`:
/// the legacy `credentials` file when it exists, `credentials.toml` otherwise.
/// A missing file is created; any other read failure or a failed write is an
/// error.
pub(super) fn record_cargo_login<Sys: FsReadToString + FsWrite>(
    cargo_home: Option<&Path>,
    registry_name: &str,
    token: &str,
) -> Result<(), LoginError> {
    let Some(cargo_home) = cargo_home else {
        return Err(LoginError::NoCargoHome);
    };
    let path = effective_credentials_file::<Sys>(cargo_home);
    let original = match Sys::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => {
            return Err(LoginError::ReadCargoCredentials { path, error });
        }
    };
    let updated = upsert_credentials_token(&original, &credentials_table(registry_name), token);
    Sys::write(&path, updated.as_bytes())
        .map_err(|error| LoginError::WriteCargoCredentials { path, error })?;
    Ok(())
}

/// The credential file to write: `credentials` when it exists (Cargo reads it
/// first), `credentials.toml` otherwise.
fn effective_credentials_file<Sys: FsReadToString>(cargo_home: &Path) -> PathBuf {
    let legacy = cargo_home.join("credentials");
    match Sys::read_to_string(&legacy) {
        Ok(_) => legacy,
        Err(_) => cargo_home.join("credentials.toml"),
    }
}

#[cfg(test)]
mod tests;
