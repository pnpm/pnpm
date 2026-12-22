//! Owner management for hosted crates, Python projects, and image
//! repositories: the accounts a document's `owners` records, which the
//! `$owners` rule token admits.
//!
//! The wire format is the crates.io owners API that `cargo owner` speaks. The
//! Python and OCI surfaces answer the same requests as a pnpr extension, since
//! neither protocol defines one.

use super::{
    AppState,
    TargetRegistry,
    authentication::{
        Action,
        AuthedCaller,
        Ownership,
        authorize_with_ownership,
    },
    documents::{
        HostedDocument,
        read_hosted_document,
    },
    ecosystem::addressed_registry,
    package_reads::{
        RegistrySource,
        resolve_ecosystem_source,
    },
    private_no_cache,
    request_access::require_caller,
    resolve_write_target_for,
};
use axum::{
    body::Bytes,
    extract::{
        DefaultBodyLimit,
        Path,
        State,
    },
    response::{
        IntoResponse,
        Response,
    },
    routing::{
        MethodRouter,
        get,
    },
};
use pnpr_error::RegistryError;
use pnpr_package_name::CanonicalPackageName;
use pnpr_policy::Identity;
use pnpr_storage::{
    DOCUMENT_WRITE_RETRIES,
    DocumentUpdate,
};
use serde::Deserialize;
use serde_json::{
    Value,
    json,
};
use std::collections::HashMap;

/// The owner requests of the Python and OCI surfaces, which answer errors as
/// the rest of pnpr's own API does. The route captures the package name as
/// `name`.
pub(super) fn owner_routes<Document: HostedDocument + Send + 'static>() -> MethodRouter<AppState> {
    get(list::<Document>)
        .put(add::<Document>)
        .delete(remove::<Document>)
        .layer(DefaultBodyLimit::max(MAX_OWNER_BODY_BYTES))
}

/// The largest owner request body a surface accepts.
pub(super) const MAX_OWNER_BODY_BYTES: usize = 64 * 1024;
/// The most owners one request may name.
const MAX_OWNER_LOGINS: usize = 100;

async fn list<Document: HostedDocument>(
    State(state): State<AppState>,
    AuthedCaller(identity): AuthedCaller,
    TargetRegistry(registry): TargetRegistry,
    Path(params): Path<HashMap<String, String>>,
) -> Response {
    let listed =
        list_owners::<Document>(&state, &identity, registry.as_deref(), params.get("name")).await;
    private_no_cache(listed.map(axum::Json).into_response())
}

async fn add<Document: HostedDocument>(
    State(state): State<AppState>,
    AuthedCaller(identity): AuthedCaller,
    TargetRegistry(registry): TargetRegistry,
    Path(params): Path<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    let request = OwnerRequest { registry: registry.as_deref(), name: params.get("name"), body };
    let changed = change_owners::<Document>(&state, &identity, request, OwnerChange::Add).await;
    private_no_cache(changed.map(axum::Json).into_response())
}

async fn remove<Document: HostedDocument>(
    State(state): State<AppState>,
    AuthedCaller(identity): AuthedCaller,
    TargetRegistry(registry): TargetRegistry,
    Path(params): Path<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    let request = OwnerRequest { registry: registry.as_deref(), name: params.get("name"), body };
    let changed = change_owners::<Document>(&state, &identity, request, OwnerChange::Remove).await;
    private_no_cache(changed.map(axum::Json).into_response())
}

/// `{"users": [{"id": 1, "login": "alice", "name": "alice"}]}`. An owner whose
/// account no longer exists is listed by its account ID, which is also what
/// removes it.
pub(super) async fn list_owners<Document: HostedDocument>(
    state: &AppState,
    identity: &Identity,
    registry: Option<&str>,
    name: Option<&String>,
) -> Result<Value, RegistryError> {
    let key = parse_name::<Document>(name)?;
    let target =
        addressed_registry(state, registry, Document::ECOSYSTEM).ok_or(RegistryError::NotFound)?;
    let RegistrySource::Hosted(source) =
        resolve_ecosystem_source(state, &target, Document::ECOSYSTEM, key.as_str())
    else {
        return Err(RegistryError::NotFound);
    };
    let document = read_hosted_document::<Document>(state, identity, &source, &key)
        .await?
        .ok_or(RegistryError::NotFound)?;
    let mut users = Vec::with_capacity(document.owners().len());
    for (position, id) in document.owners().iter().enumerate() {
        let login = state.inner.identity.auth.users
            .active_account_name(id)
            .await?
            .unwrap_or_else(|| id.clone());
        // Cargo requires a numeric `id` and only displays `login` and `name`.
        users.push(json!({ "id": position + 1, "login": login, "name": login }));
    }
    Ok(json!({ "users": users }))
}

/// An owner change as the request carries it.
pub(super) struct OwnerRequest<'request> {
    pub(super) registry: Option<&'request str>,
    pub(super) name: Option<&'request String>,
    /// `{"users": ["alice", "bob"]}`.
    pub(super) body: Bytes,
}

#[derive(Clone, Copy)]
pub(super) enum OwnerChange {
    Add,
    Remove,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnerLogins {
    users: Vec<String>,
}

/// Add or remove owners, answering `{"ok": true, "msg": ...}`. Only an owner
/// or one of the `auth.admins` may, and the package must keep at least one
/// owner. Adding an owner already listed, or removing one that is not,
/// changes nothing.
pub(super) async fn change_owners<Document: HostedDocument>(
    state: &AppState,
    identity: &Identity,
    request: OwnerRequest<'_>,
    change: OwnerChange,
) -> Result<Value, RegistryError> {
    let key = parse_name::<Document>(request.name)?;
    require_caller(identity, &format!("the owners of {:?}", key.as_str()))?;
    let logins = parse_logins(&request.body)?;
    let target =
        resolve_write_target_for(state, identity, request.registry, Document::ECOSYSTEM, &key)?;
    let storage = state.inner.storage.for_hosted(&target.namespace, Document::ECOSYSTEM);
    let _guard = state.inner.locks.packages.lock(key.as_str()).await;
    // Turn away a caller who may not change the owners before looking up the
    // accounts the request names. The check inside the retry decides.
    let current =
        storage.read_hosted_document_for_update(&key).await?.ok_or(RegistryError::NotFound)?;
    let current = parse_current::<Document>(&key, &current.bytes)?;
    let source = RegistrySource::Hosted(target.source.clone());
    let authorize =
        |owners: &[String]| authorize_owner_change(state, identity, &source, (&key, owners));
    authorize(current.owners())?;
    let requested = account_ids(state, &logins, change).await?;
    let outcome = storage.update_hosted_document_with_retry(
        &key,
        DOCUMENT_WRITE_RETRIES,
        identity.user_id(),
        |bytes| {
            let Some(bytes) = bytes else { return Ok(None) };
            let mut document = parse_current::<Document>(&key, bytes)?;
            authorize(document.owners())?;
            apply_change(&key, document.owners_mut(), &requested, change)?;
            Ok(Some(document.to_bytes()))
        },
    )
    .await?;
    if outcome == DocumentUpdate::NotFound {
        return Err(RegistryError::NotFound);
    }
    log_owners_changed(identity, &key, &target.source, change, &logins);
    Ok(json!({ "ok": true, "msg": change_message(&key, change, &logins) }))
}

fn parse_name<Document: HostedDocument>(
    name: Option<&String>,
) -> Result<CanonicalPackageName, RegistryError> {
    let name = name.ok_or(RegistryError::NotFound)?;
    CanonicalPackageName::parse(name, Document::ECOSYSTEM).map_err(|_| RegistryError::NotFound)
}

fn parse_logins(body: &[u8]) -> Result<Vec<String>, RegistryError> {
    let request: OwnerLogins = serde_json::from_slice(body)
        .map_err(|err| RegistryError::BadRequest {
            reason: format!(r#"expected {{"users": [<login>, ...]}}: {err}"#),
        })?;
    let mut users = request.users;
    if users.is_empty() {
        return Err(RegistryError::BadRequest { reason: "users must not be empty".to_string() });
    }
    let mut seen = std::collections::HashSet::new();
    users.retain(|user| seen.insert(user.clone()));
    if users.len() > MAX_OWNER_LOGINS {
        return Err(RegistryError::BadRequest {
            reason: format!("users must name at most {MAX_OWNER_LOGINS} accounts"),
        });
    }
    Ok(users)
}

/// An owner a request names: the login it sent, and the active account
/// that login names, if any.
struct RequestedOwner {
    login: String,
    account: Option<String>,
}

/// The accounts `logins` name. An owner to add must be an active account.
/// An owner to remove may also be named by its account ID, which is how an
/// owner whose account was deleted is listed.
async fn account_ids(
    state: &AppState,
    logins: &[String],
    change: OwnerChange,
) -> Result<Vec<RequestedOwner>, RegistryError> {
    let users = &state.inner.identity.auth.users;
    let mut requested = Vec::with_capacity(logins.len());
    for login in logins {
        let account = users.active_account_id(login).await?;
        if account.is_none() && matches!(change, OwnerChange::Add) {
            return Err(RegistryError::BadRequest { reason: format!("unknown user {login:?}") });
        }
        requested.push(RequestedOwner { login: login.clone(), account });
    }
    Ok(requested)
}

fn parse_current<Document: HostedDocument>(
    key: &CanonicalPackageName,
    bytes: &[u8],
) -> Result<Document, RegistryError> {
    let document = Document::parse(bytes).map_err(RegistryError::Json)?;
    if document.format_version() > Document::FORMAT_VERSION {
        return Err(RegistryError::DocumentFormatTooNew {
            document: key.as_str().to_string(),
            format_version: document.format_version(),
            supported_version: Document::FORMAT_VERSION,
        });
    }
    Ok(document)
}

/// Checked against the document being rewritten, so an owner removed by a
/// concurrent write cannot change the owners afterwards.
fn authorize_owner_change(
    state: &AppState,
    identity: &Identity,
    source: &RegistrySource,
    (key, owners): (&CanonicalPackageName, &[String]),
) -> Result<(), RegistryError> {
    let allowed = identity
        .user_id()
        .is_some_and(|caller| {
            state.inner.config.identity.admins.contains(caller)
                || owners
                    .iter()
                    .any(|owner| owner == caller)
        });
    if allowed {
        return authorize_with_ownership(
            state,
            identity,
            source,
            (key.as_str(), &Ownership::Owners(owners)),
            Action::Annotate,
        );
    }
    Err(RegistryError::Forbidden {
        user: identity
            .username()
            .unwrap_or_default()
            .to_string(),
        action: "change the owners of",
        resource: format!("{:?}", key.as_str()),
    })
}

fn apply_change(
    key: &CanonicalPackageName,
    owners: &mut Vec<String>,
    requested: &[RequestedOwner],
    change: OwnerChange,
) -> Result<(), RegistryError> {
    for owner in requested {
        match change {
            OwnerChange::Add => add_owner(owners, owner),
            OwnerChange::Remove => remove_owner(owners, owner),
        }
    }
    if owners.is_empty() {
        return Err(RegistryError::BadRequest {
            reason: format!("{:?} must keep at least one owner", key.as_str()),
        });
    }
    Ok(())
}

fn add_owner(owners: &mut Vec<String>, owner: &RequestedOwner) {
    if let Some(account) = &owner.account
        && !owners.contains(account)
    {
        owners.push(account.clone());
    }
}

/// A login that is itself a listed owner's account ID removes that owner,
/// even when an active account has that ID as its login.
fn remove_owner(owners: &mut Vec<String>, owner: &RequestedOwner) {
    let id =
        if owners.contains(&owner.login) { Some(&owner.login) } else { owner.account.as_ref() };
    owners.retain(|existing| Some(existing) != id);
}

fn change_message(key: &CanonicalPackageName, change: OwnerChange, logins: &[String]) -> String {
    let logins = logins.join(", ");
    match change {
        OwnerChange::Add => format!("added {logins} as owners of {}", key.as_str()),
        OwnerChange::Remove => format!("removed {logins} from the owners of {}", key.as_str()),
    }
}

fn log_owners_changed(
    identity: &Identity,
    key: &CanonicalPackageName,
    source: &str,
    change: OwnerChange,
    logins: &[String],
) {
    let action = match change {
        OwnerChange::Add => "package.add_owners",
        OwnerChange::Remove => "package.remove_owners",
    };
    let actor = crate::audit::Actor::of(identity);
    let owners = logins.join(",");
    crate::audit!(
        actor,
        action,
        package = %key.as_str(),
        registry = %source,
        owners = %owners,
        "package owners changed",
    );
}
