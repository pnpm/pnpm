//! SCIM 2.0 (RFC 7643, RFC 7644) message shapes for the `User` resource.

use super::{
    super::RegistryError,
    directory::ScimUser,
};
use serde_json::{
    Map,
    Value,
    json,
};

pub(super) const USER_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:User";
const LIST_SCHEMA: &str = "urn:ietf:params:scim:api:messages:2.0:ListResponse";
const PATCH_SCHEMA: &str = "urn:ietf:params:scim:api:messages:2.0:PatchOp";

/// The most keys a PATCH path may name: a schema URN, an attribute, and a
/// sub-attribute, as in `urn:...:User:manager.value`.
const MAX_PATH_DEPTH: usize = 3;

/// Attributes pnpr derives itself or never stores.
const MANAGED_ATTRIBUTES: [&str; 6] = ["schemas", "id", "meta", "userName", "active", "password"];

/// A user as the SCIM API returns it.
pub(super) fn user_resource(username: &str, user: &ScimUser, location: &str) -> Value {
    let mut resource = user.attributes.clone();
    resource.insert("schemas".to_string(), json!([USER_SCHEMA]));
    resource.insert("id".to_string(), json!(username));
    resource.insert("userName".to_string(), json!(user.username));
    resource.insert("active".to_string(), json!(user.active));
    resource.insert("meta".to_string(), json!({ "resourceType": "User", "location": location }));
    Value::Object(resource)
}

pub(super) fn list_response(resources: &[Value], total: usize, start_index: usize) -> Value {
    json!({
        "schemas": [LIST_SCHEMA],
        "totalResults": total,
        "startIndex": start_index,
        "itemsPerPage": resources.len(),
        "Resources": resources,
    })
}

/// The `userName` and the user a `POST` or `PUT` body describes. `active`
/// defaults to `true`.
pub(super) fn parse_user(body: &Value) -> Result<(String, ScimUser), RegistryError> {
    let object =
        body.as_object().ok_or_else(|| invalid("the body must be a JSON object".to_owned()))?;
    let username = object
        .get("userName")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| invalid("userName is required".to_owned()))?;
    let active = object
        .get("active")
        .map(parse_active)
        .unwrap_or(Ok(true))?;
    let mut attributes = object
        .iter()
        .filter(|(key, _)| !MANAGED_ATTRIBUTES.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    normalize_external_id(&mut attributes)?;
    Ok((username.to_string(), ScimUser { username: username.to_string(), active, attributes }))
}

/// Apply a `PatchOp` body to `user`. `active` and top-level or `name.*`
/// attributes change. Operations on a filtered path such as
/// `emails[type eq "work"].value` are accepted and ignored.
pub(super) fn apply_patch(user: &mut ScimUser, body: &Value) -> Result<(), RegistryError> {
    let schemas = body.get("schemas").and_then(Value::as_array);
    if !schemas.is_some_and(|schemas| {
        schemas
            .iter()
            .any(|schema| schema == PATCH_SCHEMA)
    }) {
        return Err(invalid("a PATCH body must use the PatchOp schema".to_owned()));
    }
    let operations = body
        .get("Operations")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("Operations is required".to_owned()))?;
    for operation in operations {
        apply_operation(user, operation)?;
    }
    normalize_external_id(&mut user.attributes)
}

fn apply_operation(user: &mut ScimUser, operation: &Value) -> Result<(), RegistryError> {
    let op = operation
        .get("op")
        .and_then(Value::as_str)
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| invalid("every operation needs an op".to_owned()))?;
    let value = operation.get("value");
    match (op.as_str(), operation.get("path").and_then(Value::as_str)) {
        ("add" | "replace", None) => {
            let values = value
                .and_then(Value::as_object)
                .ok_or_else(|| {
                    invalid("an operation without a path needs an object value".to_owned())
                })?;
            let _ = external_id_key(values)?;
            values.iter().try_for_each(|(path, value)| set(user, path, value))
        }
        ("add" | "replace", Some(path)) => set(
            user,
            path,
            value.ok_or_else(|| invalid("add and replace need a value".to_owned()))?,
        ),
        ("remove", Some(path)) => remove(user, path),
        _ => Err(invalid(format!("unsupported PATCH operation {op:?}"))),
    }
}

/// What a PATCH `path` names on a user.
enum Attribute<'path> {
    /// A filtered path, which this server leaves alone.
    Filtered,
    UserName,
    Active,
    /// A stored attribute, by its keys.
    Stored(Vec<&'path str>),
}

fn set(user: &mut ScimUser, path: &str, value: &Value) -> Result<(), RegistryError> {
    match attribute_at(path)? {
        Attribute::Filtered => {}
        Attribute::UserName => {
            let name = value
                .as_str()
                .filter(|name| !name.is_empty())
                .ok_or_else(invalid_username)?;
            user.username = name.to_string();
        }
        Attribute::Active => user.active = parse_active(value)?,
        Attribute::Stored(keys) => set_nested(&mut user.attributes, &keys, Some(value)),
    }
    Ok(())
}

fn remove(user: &mut ScimUser, path: &str) -> Result<(), RegistryError> {
    match attribute_at(path)? {
        Attribute::Filtered => {}
        Attribute::UserName => return Err(invalid_username()),
        Attribute::Active => user.active = false,
        Attribute::Stored(keys) => set_nested(&mut user.attributes, &keys, None),
    }
    Ok(())
}

fn invalid_username() -> RegistryError {
    invalid("userName must be a nonempty string".to_owned())
}

/// The attribute `path` names, refusing one PATCH may not change.
fn attribute_at(path: &str) -> Result<Attribute<'_>, RegistryError> {
    let path = user_attribute_path(path);
    if path.contains('[') {
        return Ok(Attribute::Filtered);
    }
    if path.eq_ignore_ascii_case("userName") {
        return Ok(Attribute::UserName);
    }
    if path.eq_ignore_ascii_case("active") {
        return Ok(Attribute::Active);
    }
    if MANAGED_ATTRIBUTES
        .iter()
        .any(|managed| managed.eq_ignore_ascii_case(path))
    {
        return Err(RegistryError::BadRequest {
            reason: format!("{path} cannot be changed through PATCH"),
        });
    }
    let path = if path.eq_ignore_ascii_case("externalId") { "externalId" } else { path };
    let keys = attribute_keys(path);
    if keys.len() > MAX_PATH_DEPTH {
        return Err(RegistryError::BadRequest {
            reason: format!("PATCH path {path:?} nests deeper than {MAX_PATH_DEPTH} levels"),
        });
    }
    Ok(Attribute::Stored(keys))
}

/// The keys of `path` in a stored resource. An extension attribute such as
/// `urn:ietf:params:scim:schemas:extension:enterprise:2.0:User:manager.value`
/// lives under its schema URN, which itself contains dots.
fn attribute_keys(path: &str) -> Vec<&str> {
    let (urn, attribute) = match path.rsplit_once(':') {
        // A whole schema URN, as an operation without a path names it.
        Some((_, "User")) => return vec![path],
        Some((urn, attribute)) if path.starts_with("urn:") => (Some(urn), attribute),
        _ => (None, path),
    };
    urn.into_iter()
        .chain(attribute.split('.'))
        .collect()
}

/// Set or, with `None`, remove the value under `keys`, creating the objects
/// on the way.
fn set_nested(attributes: &mut Map<String, Value>, keys: &[&str], value: Option<&Value>) {
    let [key, rest @ ..] = keys else { return };
    if rest.is_empty() {
        match value {
            Some(value) => attributes.insert((*key).to_string(), value.clone()),
            None => attributes.remove(*key),
        };
        return;
    }
    let entry = attributes
        .entry((*key).to_string())
        .or_insert_with(|| json!({}));
    if !entry.is_object() {
        *entry = json!({});
    }
    if let Some(object) = entry.as_object_mut() {
        set_nested(object, rest, value);
    }
}

/// SCIM `active`, which some clients send as the string `"True"` or
/// `"False"`.
fn parse_active(value: &Value) -> Result<bool, RegistryError> {
    match value {
        Value::Bool(active) => Ok(*active),
        Value::String(text) if text.eq_ignore_ascii_case("true") => Ok(true),
        Value::String(text) if text.eq_ignore_ascii_case("false") => Ok(false),
        _ => Err(invalid("active must be a boolean".to_owned())),
    }
}

/// The username a `filter` asks for. Only `userName eq "<name>"` is
/// supported, which is what identity providers send to find an account.
pub(super) fn parse_filter(filter: &str) -> Result<String, RegistryError> {
    let mut parts = filter.trim().splitn(3, ' ');
    let attribute = parts.next().unwrap_or_default();
    let operator = parts.next().unwrap_or_default();
    let value = parts.next().unwrap_or_default().trim();
    let quoted = value
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'));
    match quoted {
        Some(name)
            if attribute.eq_ignore_ascii_case("userName")
                && operator.eq_ignore_ascii_case("eq") =>
        {
            Ok(name.replace(r#"\""#, r#"""#))
        }
        _ => Err(RegistryError::BadRequest {
            reason: format!(r#"unsupported filter {filter:?}; pnpr supports userName eq "<name>""#),
        }),
    }
}

fn invalid(reason: String) -> RegistryError {
    RegistryError::BadRequest { reason }
}

fn user_attribute_path(path: &str) -> &str {
    path.strip_prefix(USER_SCHEMA)
        .map(|rest| rest.trim_start_matches(':'))
        .unwrap_or(path)
}

fn external_id_key(attributes: &Map<String, Value>) -> Result<Option<String>, RegistryError> {
    let mut entries = attributes
        .iter()
        .filter(|(key, _)| user_attribute_path(key).eq_ignore_ascii_case("externalId"));
    let Some((key, value)) = entries.next() else { return Ok(None) };
    if entries.next().is_some() {
        return Err(invalid("externalId must appear only once".to_owned()));
    }
    if value.as_str().is_none_or(str::is_empty) {
        return Err(invalid("externalId must be a nonempty string".to_owned()));
    }
    Ok(Some(key.clone()))
}

fn normalize_external_id(attributes: &mut Map<String, Value>) -> Result<(), RegistryError> {
    if let Some(key) = external_id_key(attributes)? {
        let value = attributes.remove(&key).expect("attribute exists");
        attributes.insert("externalId".to_string(), value);
    }
    Ok(())
}
