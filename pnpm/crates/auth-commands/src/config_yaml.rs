//! The global `config.yaml` half of `pnpm login` / `pnpm logout`.
//!
//! A login's token goes to `auth.ini`, but the route `--scope` asks for goes
//! to `registries`, the setting that declares which registry a scope resolves
//! from. `_auth` can hold a token for the same registry and outranks
//! `auth.ini`, so a login drops the entry its new token replaces, and a logout
//! drops the one it revokes.
//!
//! Every function here is a pure text-to-value transformation. The caller
//! reads the document, hands it over, and writes the returned values back
//! through its own capability seam, so the merge rules are testable without
//! a filesystem.

use pnpm_config::json_auth_credential_key;
use serde_json::{
    Map,
    Value,
};

/// Base name of pnpm's global config file, inside `configDir`.
pub const GLOBAL_CONFIG_YAML_FILENAME: &str = "config.yaml";

/// The `_auth` scope key standing for the registry itself, used when a login
/// claims no package scope. Matches `pnpm-config`'s `DEFAULT_REGISTRY_SCOPE`.
const DEFAULT_SCOPE: &str = "@";

/// The top-level key holding registry credentials.
const AUTH_KEY: &str = "_auth";

/// The top-level key holding registry declarations.
const REGISTRIES_KEY: &str = "registries";

/// The document does not parse as a YAML mapping, so no merge can preserve
/// what it already holds.
#[derive(Debug, derive_more::Display, derive_more::Error, miette::Diagnostic)]
#[display("Failed to parse the global config file as YAML: {source}")]
#[diagnostic(code(ERR_PNPM_AUTH_CONFIG_YAML_PARSE))]
pub struct ParseConfigYamlError {
    #[error(source)]
    source: Box<serde_saphyr::Error>,
}

/// The top-level fields a login or logout wants written back, each paired
/// with the value to set. A `null` value deletes the key.
pub type ConfigYamlFields = Vec<(&'static str, Value)>;

/// The fields recording a login for `scope` at `registry`: the `_auth`
/// credentials the new token replaces are dropped, and a scoped login routes
/// the scope to `registry`.
///
/// `registry` must already be normalized, since it is matched against the
/// keys of both settings.
///
/// An unscoped login writes no route: declaring the registry's `scopes` would
/// claim it as the default for resolution, which logging in does not decide.
pub fn login_fields(
    document: Option<&str>,
    registry: &str,
    scope: Option<&str>,
) -> Result<ConfigYamlFields, ParseConfigYamlError> {
    let root = parse_document(document)?;
    let mut fields: ConfigYamlFields =
        auth_without(&root, registry, scope.unwrap_or(DEFAULT_SCOPE))
            .map(|auth| (AUTH_KEY, auth))
            .into_iter()
            .collect();
    if let Some(scope) = scope {
        fields.push((REGISTRIES_KEY, registries_with_route(&root, registry, scope)));
    }
    Ok(fields)
}

/// The fields dropping `registry`'s own credential, the one a `pnpm logout`
/// revokes, or an empty list when it holds none.
///
/// Tokens the same registry holds for package scopes are separate grants that
/// were not revoked, so they stay: taking them away would lose access to them
/// without ending them. The route outlives the credential too. Which registry
/// a scope resolves from is a preference the user may still want, and
/// `pnpm logout` has never claimed to unpick it.
pub fn logout_fields(
    document: Option<&str>,
    registry: &str,
) -> Result<ConfigYamlFields, ParseConfigYamlError> {
    let root = parse_document(document)?;
    Ok(auth_without(&root, registry, DEFAULT_SCOPE)
        .map(|auth| (AUTH_KEY, auth))
        .into_iter()
        .collect())
}

/// The value rolling a login's write to `key` back to what `prior` held,
/// computed from the document as it stands now so entries a concurrent login
/// saved survive. For `_auth`, the credential `registry` holds for
/// `scope` returns to its snapshot value, and only when no concurrent login
/// has put one back in the meantime. For `registries`, the route for
/// `scope` returns to where the snapshot pointed it, and no route another
/// login wrote is touched. Any other key returns to its snapshot value.
pub fn rollback_field(
    current: Option<&str>,
    prior: Option<&str>,
    key: &str,
    registry: &str,
    scope: Option<&str>,
) -> Result<Value, ParseConfigYamlError> {
    let now = parse_document(current)?;
    let was = parse_document(prior)?;
    let scope = scope.unwrap_or(DEFAULT_SCOPE);
    match key {
        AUTH_KEY => Ok(auth_restored(&now, &was, registry, scope)),
        REGISTRIES_KEY => Ok(registries_restored(&now, &was, registry, scope)),
        _ => Ok(now
            .get(key)
            .cloned()
            .unwrap_or(Value::Null)),
    }
}

/// The `_auth` setting with only the credential `registry` holds for `scope`
/// rolled back to what `was` held. An absent snapshot value removes the
/// scope; one a concurrent login has already written again stays.
fn auth_restored(
    now: &Map<String, Value>,
    was: &Map<String, Value>,
    registry: &str,
    scope: &str,
) -> Value {
    let Ok(credential_key) = json_auth_credential_key(registry) else {
        // An unrecordable registry cannot have been written, so the field
        // holds whatever the document holds.
        return now
            .get(AUTH_KEY)
            .cloned()
            .unwrap_or(Value::Null);
    };
    let mut auth = object_at(now, AUTH_KEY).unwrap_or_default();
    let prior_credential = object_at(was, AUTH_KEY)
        .and_then(|prior_auth| credential_at(&prior_auth, &credential_key, scope));
    match prior_credential {
        Some((registry_url, token)) => {
            restore_credential(&mut auth, &credential_key, &registry_url, scope, token);
        }
        None => drop_credential(&mut auth, &credential_key, scope),
    }
    if auth.is_empty() { Value::Null } else { Value::Object(auth) }
}

/// The credential `auth` holds for `scope` under a registry's credential key.
fn credential_at(
    auth: &Map<String, Value>,
    credential_key: &str,
    scope: &str,
) -> Option<(String, Value)> {
    auth.iter()
        .find_map(|(registry_url, entry)| {
            if json_auth_credential_key(registry_url).is_ok_and(|key| key == credential_key) {
                entry
                    .get(scope)
                    .cloned()
                    .map(|token| (registry_url.clone(), token))
            } else {
                None
            }
        })
}

/// Puts `token` back as the credential `scope` holds under `credential_key`,
/// unless the document already holds one there again: that is a concurrent
/// login's, and restoring the snapshot's would undo its success.
fn restore_credential(
    auth: &mut Map<String, Value>,
    credential_key: &str,
    registry_url: &str,
    scope: &str,
    token: Value,
) {
    if credential_at(auth, credential_key, scope).is_some() {
        return;
    }
    let entry = auth
        .entry(registry_url.to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if let Some(scopes) = entry.as_object_mut() {
        scopes.insert(scope.to_owned(), token);
    }
}

/// Takes the credential `scope` holds under `credential_key` away, dropping
/// the credential entry when nothing is left under it.
fn drop_credential(auth: &mut Map<String, Value>, credential_key: &str, scope: &str) {
    if let Some(scopes) = auth.get_mut(credential_key).and_then(Value::as_object_mut) {
        scopes.remove(scope);
        if scopes.is_empty() {
            auth.remove(credential_key);
        }
    }
}

/// `registries` with only the route for `scope` rolled back to what
/// `was` held. A route another login wrote for the scope is that login's
/// success: the rollback undoes the route this login wrote, and restores the
/// snapshot's route only while no concurrent login has rerouted the scope in
/// the meantime, since the reader refuses a `registries` that routes one
/// scope to two registries. Routes to other scopes are never touched.
fn registries_restored(
    now: &Map<String, Value>,
    was: &Map<String, Value>,
    registry: &str,
    scope: &str,
) -> Value {
    let mut registries = object_at(now, REGISTRIES_KEY).unwrap_or_default();
    let was_registries = object_at(was, REGISTRIES_KEY).unwrap_or_default();
    if registries.values().any(Value::is_string) {
        registries_restored_flat(&mut registries, &was_registries, registry, scope);
    } else {
        registries_restored_declared(&mut registries, &was_registries, registry, scope);
    }
    if registries.is_empty() { Value::Null } else { Value::Object(registries) }
}

/// The `<scope>: <url>` shape: the route for the scope is one entry.
fn registries_restored_flat(
    registries: &mut Map<String, Value>,
    was: &Map<String, Value>,
    registry: &str,
    scope: &str,
) {
    match registries.get(scope).and_then(Value::as_str) {
        // A concurrent login has rerouted the scope somewhere else; its
        // success stays.
        Some(route) if route != registry => return,
        _ => {}
    }
    match was.get(scope).filter(|route| route.is_string()) {
        Some(route) => {
            registries.insert(scope.to_owned(), route.clone());
        }
        None => {
            registries.remove(scope);
        }
    }
}

/// The `<url>: { scopes: [...] }` shape: the membership this login wrote (at
/// `registry`) rolls back, and the snapshot's membership elsewhere returns
/// only while no concurrent login has rerouted the scope in the meantime.
fn registries_restored_declared(
    registries: &mut Map<String, Value>,
    was: &Map<String, Value>,
    registry: &str,
    scope: &str,
) {
    let rerouted_elsewhere = registries
        .iter()
        .any(|(url, entry)| {
            url != registry
                && entry
                    .get("scopes")
                    .and_then(Value::as_array)
                    .is_some_and(|scopes| {
                        scopes
                            .iter()
                            .any(|existing| existing.as_str() == Some(scope))
                    })
        });
    if !rerouted_elsewhere {
        for (url, declaration) in was {
            let had_scope = declaration
                .get("scopes")
                .and_then(Value::as_array)
                .is_some_and(|scopes| {
                    scopes
                        .iter()
                        .any(|existing| existing.as_str() == Some(scope))
                });
            if had_scope && !registries.contains_key(url) {
                let mut declaration = declaration.clone();
                if let Some(scopes) = declaration.get_mut("scopes").and_then(Value::as_array_mut) {
                    scopes.retain(|existing| existing.as_str() == Some(scope));
                }
                registries.insert(url.clone(), declaration);
            }
        }
    }
    for (url, entry) in &mut *registries {
        let had_scope = was
            .get(url)
            .and_then(|declaration| declaration.get("scopes"))
            .and_then(Value::as_array)
            .map(|scopes| scopes.iter())
            .is_some_and(|mut entries| entries.any(|existing| existing.as_str() == Some(scope)));
        rollback_declaration(entry, had_scope, scope, url == registry, rerouted_elsewhere);
    }
    registries.retain(|_, entry| {
        entry
            .as_object()
            .is_none_or(|declaration| !declaration.is_empty())
    });
}

/// Rolls one registry declaration's `scopes` list back. A membership the
/// login wrote (at its own registry, absent from the snapshot) goes; a
/// membership anything else wrote is that login's success and stays. The
/// snapshot's membership returns only while no concurrent login holds the
/// scope elsewhere. An entry left with nothing to declare stays empty; the
/// caller drops it.
fn rollback_declaration(
    entry: &mut Value,
    had_scope: bool,
    scope: &str,
    is_login_registry: bool,
    rerouted_elsewhere: bool,
) {
    let Some(declaration) = entry.as_object_mut() else {
        return;
    };
    let Some(scopes) = declaration.get_mut("scopes").and_then(Value::as_array_mut) else {
        restore_snapshot_scope(declaration, had_scope, scope, rerouted_elsewhere);
        return;
    };
    rollback_stored_scope(scopes, had_scope, scope, is_login_registry, rerouted_elsewhere);
    if scopes.is_empty() {
        declaration.remove("scopes");
    }
}

/// Restores the snapshot's membership when the declaration holds no `scopes`
/// list: it returns unless a concurrent login has rerouted the scope
/// elsewhere.
fn restore_snapshot_scope(
    declaration: &mut Map<String, Value>,
    had_scope: bool,
    scope: &str,
    rerouted_elsewhere: bool,
) {
    if had_scope && !rerouted_elsewhere {
        declaration.insert(
            "scopes".to_owned(),
            Value::Array(vec![Value::String(scope.to_owned())]),
        );
    }
}

/// Rolls one stored `scopes` list back. A membership the login wrote (at its
/// own registry, absent from the snapshot) goes; a membership anything else
/// wrote is that login's success and stays. The snapshot's membership returns
/// only while no concurrent login holds the scope elsewhere.
fn rollback_stored_scope(
    scopes: &mut Vec<Value>,
    had_scope: bool,
    scope: &str,
    is_login_registry: bool,
    rerouted_elsewhere: bool,
) {
    let present = scopes
        .iter()
        .any(|existing| existing.as_str() == Some(scope));
    if had_scope && !present {
        if !rerouted_elsewhere {
            scopes.push(Value::String(scope.to_owned()));
        }
    } else if !had_scope && present && is_login_registry {
        scopes.retain(|existing| existing.as_str() != Some(scope));
    }
}

fn parse_document(document: Option<&str>) -> Result<Map<String, Value>, ParseConfigYamlError> {
    let Some(text) = document.filter(|text| !text.trim().is_empty()) else {
        return Ok(Map::new());
    };
    match serde_saphyr::from_str::<Option<Value>>(text) {
        Ok(Some(Value::Object(root))) => Ok(root),
        // A document that is valid YAML but not a mapping holds no settings
        // to preserve, so the fields replace it wholesale.
        Ok(_) => Ok(Map::new()),
        Err(source) => Err(ParseConfigYamlError { source: Box::new(source) }),
    }
}

/// `_auth` without the credentials `scope` holds, or `None` when it holds
/// none. Returns `Value::Null` when nothing is left, which deletes the key.
///
/// Only `registry`'s credential is dropped. A token another registry holds
/// for the same scope is a separate grant, and the reader routes nothing from
/// it.
///
/// An entry is `registry`'s when it shares the credential key the reader
/// matches tokens by (see `json_auth_credential_key`).
fn auth_without(root: &Map<String, Value>, registry: &str, scope: &str) -> Option<Value> {
    let mut auth = object_at(root, AUTH_KEY)?;
    let credential_key = json_auth_credential_key(registry).ok()?;
    let mut removed = false;
    for (url, scopes) in &mut auth {
        if json_auth_credential_key(url).as_ref() == Ok(&credential_key)
            && let Some(scopes) = scopes.as_object_mut()
        {
            removed |= scopes.remove(scope).is_some();
        }
    }
    if !removed {
        return None;
    }
    auth.retain(|_, scopes| {
        scopes
            .as_object()
            .is_none_or(|scopes| !scopes.is_empty())
    });
    Some(if auth.is_empty() { Value::Null } else { Value::Object(auth) })
}

/// Route `scope` to `registry`, in whichever of the setting's two shapes the
/// document already uses.
///
/// The shapes cannot be mixed in one map (the reader rejects a `registries`
/// that does) so a document already written as `<scope>: <url>` entries is
/// extended in that shape rather than converted.
///
/// A scope reaches one registry: the reader refuses a `registries` that
/// routes one to two, so logging the same scope in somewhere else has to take
/// it away from wherever it pointed before, or the next command to read the
/// config would fail to load it at all.
fn registries_with_route(root: &Map<String, Value>, registry: &str, scope: &str) -> Value {
    let mut registries = object_at(root, REGISTRIES_KEY).unwrap_or_default();
    if registries.values().any(Value::is_string) {
        registries.insert(scope.to_owned(), Value::String(registry.to_owned()));
        return Value::Object(registries);
    }
    for (url, entry) in &mut registries {
        if url != registry {
            unroute_scope(entry, scope);
        }
    }
    registries.retain(|_, entry| {
        entry
            .as_object()
            .is_none_or(|entry| !entry.is_empty())
    });

    let mut declaration = registries
        .get(registry)
        .and_then(as_object)
        .unwrap_or_default();
    let mut scopes = declaration
        .get("scopes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if !scopes
        .iter()
        .any(|existing| existing.as_str() == Some(scope))
    {
        scopes.push(Value::String(scope.to_owned()));
    }
    declaration.insert("scopes".to_owned(), Value::Array(scopes));
    registries.insert(registry.to_owned(), Value::Object(declaration));
    Value::Object(registries)
}

/// Drop `scope` from a registry declaration's `scopes`, and the now-empty
/// `scopes` list with it, leaving whatever else the declaration states.
fn unroute_scope(entry: &mut Value, scope: &str) {
    let Some(declaration) = entry.as_object_mut() else {
        return;
    };
    let Some(scopes) = declaration.get_mut("scopes").and_then(Value::as_array_mut) else {
        return;
    };
    scopes.retain(|existing| existing.as_str() != Some(scope));
    if scopes.is_empty() {
        declaration.remove("scopes");
    }
}

fn object_at(root: &Map<String, Value>, key: &str) -> Option<Map<String, Value>> {
    root.get(key).and_then(as_object)
}

fn as_object(value: &Value) -> Option<Map<String, Value>> {
    value.as_object().cloned()
}

#[cfg(test)]
mod tests;
