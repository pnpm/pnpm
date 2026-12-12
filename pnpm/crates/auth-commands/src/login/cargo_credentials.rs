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
    // Descend until the probe resolves to the injected scalar. A pre-existing
    // `[...__pnpm_probe__]` table nests the probe one level deeper, so only a
    // non-table probe ends the search.
    while table.get("__pnpm_probe__").is_none_or(toml::Value::is_table) {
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
    let in_string = string_content_lines(text);
    match table_position(&lines, &in_string, &table_keys) {
        Some((header, section_end)) => {
            set_token(&mut lines, &in_string, header, section_end, token_line);
        }
        None => match implicit_token_position(&lines, &in_string, &table_keys) {
            // The table is defined without a header, as a dotted key
            // (`registry.token = ...`) or an inline table
            // (`registry = { token = ... }`); update it in place instead of
            // appending a duplicate table.
            Some(index) => {
                lines[index] =
                    replace_implicit_token(&lines[index], &table_keys, token.to_string());
            }
            None => append_table(&mut lines, table.to_owned(), token_line),
        },
    }
    finish(&lines)
}

/// The line of a top-level assignment that defines `table_keys` as a table
/// containing a `token` key, without a `[table]` header.
fn implicit_token_position(
    lines: &[String],
    in_string: &[bool],
    table_keys: &[String],
) -> Option<usize> {
    for (index, line) in lines.iter().enumerate() {
        if in_string[index] {
            continue;
        }
        let Ok(parsed) = toml::from_str::<toml::Table>(line) else {
            continue;
        };
        if parsed.len() == 1 && table_defines_token(&parsed, table_keys) {
            return Some(index);
        }
    }
    None
}

/// Whether navigating `path` in `table` reaches a table holding a `token` key.
fn table_defines_token(table: &toml::Table, path: &[String]) -> bool {
    let mut current = table;
    for key in path {
        match current.get(key).and_then(toml::Value::as_table) {
            Some(inner) => current = inner,
            None => return false,
        }
    }
    current.contains_key("token")
}

/// Rewrite an assignment line so the table at `table_keys` carries `token`,
/// preserving the line's other keys.
fn replace_implicit_token(line: &str, table_keys: &[String], token: String) -> String {
    let parsed: toml::Table = toml::from_str(line).expect("the implicit token line parses");
    let (top_key, top_value) = parsed
        .into_iter()
        .next()
        .expect("a single top-level key");
    let toml::Value::Table(mut table) = top_value else { panic!("the top-level value is a table") };
    let mut cursor = &mut table;
    for key in &table_keys[1..] {
        cursor = cursor
            .get_mut(key)
            .and_then(toml::Value::as_table_mut)
            .expect("the table path exists");
    }
    cursor.insert("token".to_string(), toml::Value::String(token));
    format!("{top_key} = {}", inline_table(&table))
}

/// Serialize a table in inline form (`{ token = "...", other = 1 }`), the way
/// it appears on an assignment line.
fn inline_table(table: &toml::Table) -> String {
    let entries: Vec<String> = table
        .iter()
        .map(|(key, value)| match value {
            toml::Value::Table(inner) => format!("{key} = {}", inline_table(inner)),
            value => format!("{key} = {value}"),
        })
        .collect();
    format!("{{ {} }}", entries.join(", "))
}

/// For each line, whether it is content of a multiline string
/// (`"""..."""` / `'''...'''`) rather than TOML syntax, so header-like text
/// inside a string is never matched as a table header or an assignment.
fn string_content_lines(text: &str) -> Vec<bool> {
    let mut scanner = MultilineStringScanner::default();
    text.lines()
        .map(|line| scanner.scan_line(line))
        .collect()
}

/// Tracks whether the scan sits inside a multiline string across lines.
#[derive(Default)]
struct MultilineStringScanner {
    in_multiline: Option<char>,
}

impl MultilineStringScanner {
    /// Whether `line` starts inside a multiline string, scanning it for
    /// string delimiters so the next line's state is correct.
    fn scan_line(&mut self, line: &str) -> bool {
        let starts_in_string = self.in_multiline.is_some();
        let mut chars = line.chars().peekable();
        while let Some(char) = chars.next() {
            if self.in_multiline.is_some() {
                self.close_multiline(&mut chars, char);
            } else if char == '#' {
                // A comment runs to the end of the line.
                break;
            } else {
                self.open_string(&mut chars, char);
            }
        }
        starts_in_string
    }

    /// Only a third consecutive unescaped quote closes a multiline string.
    fn close_multiline(
        &mut self,
        chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
        char: char,
    ) {
        let Some(quote) = self.in_multiline else { return };
        // Multiline basic strings honor backslash escapes; literal ones do not.
        if quote == '"' && char == '\\' {
            chars.next();
            return;
        }
        if char == quote && chars.peek() == Some(&quote) {
            chars.next();
            if chars.peek() == Some(&quote) {
                chars.next();
                self.in_multiline = None;
            }
        }
    }

    fn open_string(&mut self, chars: &mut std::iter::Peekable<std::str::Chars<'_>>, char: char) {
        if char != '"' && char != '\'' {
            return;
        }
        let quote = char;
        if chars.peek() != Some(&quote) {
            skip_single_line(chars, quote);
            return;
        }
        chars.next();
        if chars.peek() == Some(&quote) {
            chars.next();
            self.in_multiline = Some(quote);
        }
        // Two quotes with no third are a complete empty string.
    }
}

/// Consume the rest of a single-line string opened by `quote`; basic strings
/// (`"`) honor backslash escapes, literal strings (`'`) do not.
fn skip_single_line(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, quote: char) {
    let basic = quote == '"';
    while let Some(char) = chars.next() {
        if char == '\\' && basic {
            chars.next();
        } else if char == quote {
            return;
        }
    }
}

/// The header line declaring `table_keys` and the index of the next table
/// header after it. Lines inside multiline strings are not syntax.
fn table_position(
    lines: &[String],
    in_string: &[bool],
    table_keys: &[String],
) -> Option<(usize, usize)> {
    let header = lines
        .iter()
        .zip(in_string)
        .position(|(line, in_string)| {
            !in_string && matches!(header_keys(line), Some(ref keys) if keys == table_keys)
        })?;
    let mut section_end = lines.len();
    for (index, (line, in_string)) in lines
        .iter()
        .zip(in_string)
        .enumerate()
        .skip(header + 1)
    {
        if !in_string && header_keys(line).is_some() {
            section_end = index;
            break;
        }
    }
    Some((header, section_end))
}

/// Set `token_line` under the table spanning `header..section_end`, replacing
/// an existing `token` key in place or inserting one after the header.
fn set_token(
    lines: &mut Vec<String>,
    in_string: &[bool],
    header: usize,
    section_end: usize,
    token_line: String,
) {
    let mut found: Option<TokenAssignment> = None;
    for (index, line) in lines
        .iter()
        .enumerate()
        .skip(header + 1)
        .take(section_end - header - 1)
    {
        if in_string[index] {
            continue;
        }
        let complete = assignment_key(line);
        let key = complete.clone().or_else(|| assignment_key_prefix(line));
        if key.as_deref() == Some("token") {
            found = Some(if complete.is_some() {
                TokenAssignment::Complete(index)
            } else {
                TokenAssignment::Multiline(index)
            });
            break;
        }
    }
    match found {
        Some(TokenAssignment::Complete(index)) => lines[index] = token_line,
        Some(TokenAssignment::Multiline(index)) => {
            // A multiline `token` value spans several lines; replace the
            // whole assignment so no duplicate key is left behind.
            let end = multiline_assignment_end(lines, index, section_end);
            lines.splice(index..=end, [token_line]);
        }
        None => lines.insert(header + 1, token_line),
    }
}

/// A `token` assignment found in a table section: complete on one line, or
/// opening a multiline string value.
enum TokenAssignment {
    Complete(usize),
    Multiline(usize),
}

/// The key a `key = ...` line assigns even when its value is an unterminated
/// multiline string, by parsing the text before the first `=`. `None` for
/// anything that is not an assignment (headers, comments, bare text).
fn assignment_key_prefix(line: &str) -> Option<String> {
    let (key_part, _) = line.split_once('=')?;
    if key_part.contains('#') {
        return None;
    }
    let parsed: toml::Table = toml::from_str(&format!("{} = 1", key_part.trim())).ok()?;
    parsed.keys().next().cloned()
}

/// The last line of the multiline assignment starting at `start`, found by
/// scanning for the closing string delimiter.
fn multiline_assignment_end(lines: &[String], start: usize, section_end: usize) -> usize {
    let mut scanner = MultilineStringScanner::default();
    for (index, line) in lines
        .iter()
        .enumerate()
        .skip(start)
        .take(section_end - start)
    {
        scanner.scan_line(line);
        if index > start && scanner.in_multiline.is_none() {
            return index;
        }
    }
    section_end - 1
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
    let path = effective_credentials_file::<Sys>(cargo_home)?;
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
/// first), `credentials.toml` otherwise. Only a missing legacy file falls
/// back; an unreadable one is an error, since Cargo would stop on it too.
fn effective_credentials_file<Sys: FsReadToString>(
    cargo_home: &Path,
) -> Result<PathBuf, LoginError> {
    let legacy = cargo_home.join("credentials");
    match Sys::read_to_string(&legacy) {
        Ok(_) => Ok(legacy),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Ok(cargo_home.join("credentials.toml"))
        }
        Err(error) => Err(LoginError::ReadCargoCredentials { path: legacy, error }),
    }
}

#[cfg(test)]
mod tests;
