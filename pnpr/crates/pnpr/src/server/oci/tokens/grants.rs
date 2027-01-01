//! The repository scopes a token issue grants.

use crate::server::{
    AppState,
    authentication::{
        Action,
        authorize,
        authorize_package,
    },
    package_reads::{
        RegistrySource,
        resolve_ecosystem_source,
    },
};
use pnpr_error::RegistryError;
use pnpr_policy::Identity;
use std::collections::BTreeMap;

/// The scope request a token issue carries.
pub(super) struct GrantQuery<'a> {
    pub(super) uri: &'a axum::http::Uri,
    /// Whether the parent credential can only read, which caps every scope at pull.
    pub(super) readonly: bool,
}

/// One `repository:<name>:<actions>` scope of the query.
struct GrantOne<'a> {
    scope: &'a str,
    readonly: bool,
    scopes: &'a mut BTreeMap<String, Vec<String>>,
}

/// The actions of one scope, and what the caller has been granted so far.
struct GrantActions<'a> {
    name: &'a str,
    actions: &'a str,
    readonly: bool,
    allowed: &'a mut Vec<String>,
}

/// One action of one scope.
struct GrantAction<'a> {
    name: &'a str,
    action: &'a str,
    readonly: bool,
}

/// The repository scopes this caller is granted out of the ones the query asks
/// for. A scope naming a repository the caller cannot even read is dropped,
/// not refused: the registry protocol answers an unauthorized pull with an
/// empty grant.
pub(super) async fn granted_scopes(
    state: &AppState,
    identity: &Identity,
    target: &str,
    query: &GrantQuery<'_>,
) -> Result<BTreeMap<String, Vec<String>>, RegistryError> {
    let mut scopes = BTreeMap::new();
    let pairs = url::form_urlencoded::parse(
        query.uri
            .query()
            .unwrap_or_default()
            .as_bytes(),
    );
    for (key, value) in pairs {
        if key == "service" && value != "pnpr" {
            return Err(RegistryError::BadRequest {
                reason: "invalid OCI token service".to_string(),
            });
        }
        if key != "scope" {
            continue;
        }
        for scope in value.split_whitespace() {
            grant_one_scope(
                state,
                identity,
                target,
                &mut GrantOne { scope, readonly: query.readonly, scopes: &mut scopes },
            )
            .await?;
        }
    }
    Ok(scopes)
}

async fn grant_one_scope(
    state: &AppState,
    identity: &Identity,
    target: &str,
    grant: &mut GrantOne<'_>,
) -> Result<(), RegistryError> {
    let invalid = || RegistryError::BadRequest { reason: "invalid OCI token scope".to_string() };
    let Some((resource, remainder)) = grant.scope.split_once(':') else {
        return Err(invalid());
    };
    let Some((name, actions)) = remainder.rsplit_once(':') else {
        return Err(invalid());
    };
    if resource != "repository" && resource != "repository(plugin)" {
        return Ok(());
    }
    let Ok(name) =
        pnpr_package_name::CanonicalPackageName::parse(name, pnpr_registry::Ecosystem::Oci)
    else {
        return Ok(());
    };
    if grant.scopes.len() >= 32 && !grant.scopes.contains_key(name.as_str()) {
        return Err(RegistryError::BadRequest { reason: "too many OCI token scopes".to_string() });
    }
    let source =
        resolve_ecosystem_source(state, target, pnpr_registry::Ecosystem::Oci, name.as_str());
    let allowed: &mut Vec<String> = grant.scopes
        .entry(name.as_str().to_string())
        .or_default();
    extend_granted_actions(
        state,
        identity,
        &source,
        &mut GrantActions { name: name.as_str(), actions, readonly: grant.readonly, allowed },
    )
    .await
}

async fn extend_granted_actions(
    state: &AppState,
    identity: &Identity,
    source: &RegistrySource,
    grant: &mut GrantActions<'_>,
) -> Result<(), RegistryError> {
    for action in grant.actions.split(',') {
        if grant.allowed
            .iter()
            .any(|held| held == action)
        {
            continue;
        }
        let granted = GrantAction { name: grant.name, action, readonly: grant.readonly };
        if grant_action(state, identity, source, &granted).await? {
            grant.allowed.push(action.to_string());
        }
    }
    Ok(())
}

/// Whether the caller may perform `action` on the repository. Reading it is
/// required for every action, so an unreadable repository grants nothing. A
/// denial omits the action; a failure to read the owners fails the request.
async fn grant_action(
    state: &AppState,
    identity: &Identity,
    source: &RegistrySource,
    grant: &GrantAction<'_>,
) -> Result<bool, RegistryError> {
    let operation = match grant.action {
        "pull" => Action::Read,
        "push" => Action::Publish,
        "delete" => Action::Delete,
        _ => return Ok(false),
    };
    if grant.action != "pull" && grant.readonly {
        return Ok(false);
    }
    if authorize(state, identity, source, grant.name, Action::Read).is_err() {
        return Ok(false);
    }
    let routing = state.routing();
    let namespace = match source {
        RegistrySource::Hosted(registry) => {
            routing.hosted.get(registry).map(|hosted| hosted.namespace.as_str())
        }
        _ => None,
    };
    match authorize_package(state, identity, source, grant.name, operation, namespace).await {
        Ok(()) => Ok(true),
        Err(RegistryError::Forbidden { .. } | RegistryError::Unauthenticated { .. }) => Ok(false),
        Err(err) => Err(err),
    }
}
