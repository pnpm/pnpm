//! Recording a login token in Cargo's credential file, for
//! `pnpm login --cargo-registry <name>`. Cargo reads the crates.io token from
//! `[registry]` and a named registry's token from `[registries.<name>]`. When
//! the legacy `credentials` file exists it wins over `credentials.toml`, so
//! the token is written to whichever file Cargo reads first.

use std::{
    io,
    path::{
        Path,
        PathBuf,
    },
};

use super::LoginError;
use crate::logout::{
    FsLockCredentials,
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

/// `text` with `token` set under `table`, preserving every other entry and
/// the file's formatting and comments. The edit goes through a real TOML
/// parser, so comments, quoted keys, multiline strings, dotted keys, inline
/// tables, and array tables are all handled as syntax, never as text. An
/// existing `token` key in the table is replaced in place; a missing table
/// is appended. Returns an error when `text` is not valid TOML, so a broken
/// credential file fails the login instead of being written back broken.
fn upsert_credentials_token(text: &str, table: &str, token: &str) -> Result<String, String> {
    let table_keys = header_keys(table).expect("the table we write is a valid header");
    let mut document = text
        .parse::<toml_edit::DocumentMut>()
        .map_err(|error| {
            // `error.message()` is source-free: the parse error's `Display`
            // quotes the offending line, which is credential text we must not
            // copy into the login error.
            format!("invalid TOML: {}", error.message())
        })?;
    // Descend to the table, creating missing parents as implicit tables so
    // they render as one `[a.b]` header rather than nested `[a]` / `[a.b]`.
    let (last, parents) = table_keys.split_last().expect("the table path is non-empty");
    let mut item = document.as_item_mut();
    for key in parents {
        item = table_entry(item, key, NewTable::ImplicitParent)?;
    }
    let target = table_entry(item, last, NewTable::Target)?;
    let table_like = target
        .as_table_like_mut()
        .ok_or_else(|| format!("`{}` is not a table", table_keys.join(".")))?;
    // A comment around the old token belongs to the entry it decorated;
    // replace the value in place so the comments survive the rotation.
    set_token(table_like, token);
    let mut out = document.to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

/// Set the `token` assignment in `table` to `token`. An existing entry is
/// replaced in place: `Table::insert` reformats an occupied key and clears
/// its decoration, which would drop the comments around the assignment, so
/// it is used only when the key is absent.
fn set_token(table: &mut dyn toml_edit::TableLike, token: &str) {
    let Some(existing) = table.get_mut("token") else {
        table.insert("token", toml_edit::value(token));
        return;
    };
    let mut value = toml_edit::value(token);
    if let Some(inner) = value.as_value_mut()
        && let Some(old) = existing.as_value()
    {
        *inner.decor_mut() = old.decor().clone();
    }
    *existing = value;
}

/// How a table created on the path to the target renders when absent.
#[derive(Clone, Copy)]
enum NewTable {
    /// Only a parent on the way to the target: no header of its own, so the
    /// target renders as one `[a.b]` header.
    ImplicitParent,
    /// The target itself: renders with its own header.
    Target,
}

/// The item at `key` inside `item`, creating a table there when absent.
fn table_entry<'a>(
    item: &'a mut toml_edit::Item,
    key: &str,
    kind: NewTable,
) -> Result<&'a mut toml_edit::Item, String> {
    let table_like = item
        .as_table_like_mut()
        .ok_or_else(|| format!("`{key}` is already defined as a value, not a table"))?;
    Ok(table_like
        .entry(key)
        .or_insert_with(|| {
            let mut new_table = toml_edit::Table::new();
            new_table.set_implicit(match kind {
                NewTable::ImplicitParent => true,
                NewTable::Target => false,
            });
            toml_edit::Item::Table(new_table)
        }))
}

/// Record `token` in the credential file Cargo reads first under `cargo_home`:
/// the legacy `credentials` file when it exists, `credentials.toml` otherwise.
/// A missing file is created; any other read failure, an unparsable file, or
/// a failed write is an error.
///
/// The read, edit, and write run under an exclusive advisory lock (see
/// [`FsLockCredentials`]): the write replaces the whole file from this
/// process's copy, so an overlapping login to another registry of the same
/// `cargo_home` would lose its token to this write.
pub(super) fn record_cargo_login<Sys: FsReadToString + FsWrite + FsLockCredentials>(
    cargo_home: Option<&Path>,
    registry_name: &str,
    token: &str,
) -> Result<(), LoginError> {
    let Some(cargo_home) = cargo_home else {
        return Err(LoginError::NoCargoHome);
    };
    let path = effective_credentials_file::<Sys>(cargo_home)?;
    let _lock = Sys::lock_credentials(&path)
        .map_err(|error| LoginError::LockCargoCredentials { path: path.clone(), error })?;
    let original = match Sys::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => {
            return Err(LoginError::ReadCargoCredentials { path, error });
        }
    };
    let updated = upsert_credentials_token(&original, &credentials_table(registry_name), token)
        .map_err(|reason| LoginError::InvalidCargoCredentials { path: path.clone(), reason })?;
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
