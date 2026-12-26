use super::{
    Provider,
    SessionBinding,
    SessionUser,
    rejected,
};
use base64::{
    Engine as _,
    engine::general_purpose::URL_SAFE_NO_PAD as BASE64_URL_SAFE_NO_PAD,
};
use jiff::Timestamp;
use openidconnect::{
    ClientId,
    IssuerUrl,
    Nonce,
    core::{
        CoreIdToken,
        CoreIdTokenVerifier,
        CoreJsonWebKeySet,
        CoreJwsSigningAlgorithm,
    },
};
use pnpr_config::oidc::{
    OidcBinding,
    OidcProvider,
    OidcWorkload,
};
use pnpr_error::Result;
use serde_json::Value;

pub(super) fn verify_workload(
    config: &OidcProvider,
    verifier: &CoreIdTokenVerifier<'static>,
    raw: &str,
) -> Result<()> {
    let token: CoreIdToken = raw.parse().map_err(|_| rejected())?;
    token
        .claims(verifier, |_: Option<&Nonce>| Ok(()))
        .map_err(|_| rejected())?;
    validate_claims(config, &token_payload(raw)?)
}

/// Bind verified login claims to an account and its session team grants.
///
/// A SCIM binding is resolved here against this replica's copy of the
/// directory. The session store checks it again when it stores the session,
/// so a deprovision that commits meanwhile is not missed.
pub(super) fn bound_user<SubjectBinding: AsRef<str>>(
    config: &OidcProvider,
    token: &CoreIdToken,
    resolve_subject: impl FnOnce(&str) -> Result<SubjectBinding>,
) -> Result<SessionUser> {
    let payload = token_payload(&token.to_string())?;
    validate_claims(config, &payload)?;
    let login = config.login.as_ref().ok_or_else(rejected)?;
    let (user_id, subject) = if login.scim {
        let subject = scim_subject(config, &payload)?;
        (resolve_subject(subject)?.as_ref().to_string(), subject.to_string())
    } else {
        let binding = unique_binding(login.users.iter(), &payload)?;
        (binding.user_id.clone(), binding.subject.clone())
    };
    let teams = super::groups::granted_teams(login, &payload);
    let binding = Some(SessionBinding {
        provider: config.name.clone(),
        issuer: config.issuer.clone(),
        subject,
        through_scim: login.scim,
    });
    Ok(SessionUser { user_id, teams, binding })
}

/// The subject a SCIM-bound login verified, which no workload may share.
fn scim_subject<'payload>(
    config: &OidcProvider,
    payload: &'payload Value,
) -> Result<&'payload str> {
    let subject = payload
        .get("sub")
        .and_then(Value::as_str)
        .filter(|subject| !subject.is_empty())
        .ok_or_else(rejected)?;
    if config.workloads
        .iter()
        .any(|workload| workload.identity.subject == subject)
    {
        return Err(rejected());
    }
    Ok(subject)
}

pub(super) fn token_verifier(
    config: &OidcProvider,
    jwks: &CoreJsonWebKeySet,
) -> Result<CoreIdTokenVerifier<'static>> {
    Ok(CoreIdTokenVerifier::new_public_client(
        ClientId::new(config.audience.clone()),
        IssuerUrl::new(config.issuer.clone()).map_err(|_| rejected())?,
        jwks.clone(),
    )
    .set_allowed_algs([
        CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256,
        CoreJwsSigningAlgorithm::EcdsaP256Sha256,
    ]))
}

pub(super) fn validate_claims(config: &OidcProvider, payload: &Value) -> Result<()> {
    validate_times(payload)?;
    if let Some(party) = payload.get("azp") {
        if party.as_str() != Some(config.audience.as_str()) {
            return Err(rejected());
        }
    } else if payload
        .get("aud")
        .and_then(Value::as_array)
        .is_some_and(|audiences| audiences.len() > 1)
    {
        return Err(rejected());
    }
    Ok(())
}

pub(super) fn token_payload(raw: &str) -> Result<Value> {
    if raw.len() > 16 * 1024 {
        return Err(rejected());
    }
    let payload = raw
        .split('.')
        .nth(1)
        .ok_or_else(rejected)?;
    let bytes = BASE64_URL_SAFE_NO_PAD.decode(payload).map_err(|_| rejected())?;
    serde_json::from_slice(&bytes).map_err(|_| rejected())
}

pub(super) fn validate_times(payload: &Value) -> Result<()> {
    let now = Timestamp::now().as_second();
    let issued = payload
        .get("iat")
        .and_then(Value::as_i64)
        .ok_or_else(rejected)?;
    let expires = payload
        .get("exp")
        .and_then(Value::as_i64)
        .ok_or_else(rejected)?;
    if issued > now + 60 || expires <= now || expires <= issued {
        return Err(rejected());
    }
    if let Some(not_before) = payload.get("nbf")
        && not_before
            .as_i64()
            .is_none_or(|not_before| not_before > now)
    {
        return Err(rejected());
    }
    Ok(())
}

pub(super) fn unique_binding<'binding>(
    bindings: impl Iterator<Item = &'binding OidcBinding>,
    payload: &Value,
) -> Result<&'binding OidcBinding> {
    let mut matches = bindings.filter(|binding| binding_matches(binding, payload));
    let binding = matches.next().ok_or_else(rejected)?;
    if matches.next().is_some() {
        return Err(rejected());
    }
    Ok(binding)
}

/// Record the one workload binding this token satisfies. Two matching
/// bindings make the identity ambiguous, which is rejected rather than
/// resolved by declaration order.
pub(super) fn match_workload_binding(
    provider: &Provider,
    payload: &Value,
    matched: &mut Option<OidcWorkload>,
) -> Result<()> {
    for workload in &provider.config.workloads {
        if !binding_matches(&workload.identity, payload) {
            continue;
        }
        if matched.is_some() {
            return Err(rejected());
        }
        *matched = Some(workload.clone());
    }
    Ok(())
}

pub(super) fn binding_matches(binding: &OidcBinding, payload: &Value) -> bool {
    payload.get("sub").and_then(Value::as_str) == Some(binding.subject.as_str())
        && binding.claims
            .iter()
            .all(|(key, expected)| {
                payload.get(key).and_then(Value::as_str) == Some(expected.as_str())
            })
}
