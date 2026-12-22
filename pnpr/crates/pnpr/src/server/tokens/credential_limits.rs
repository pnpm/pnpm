use pnpr_error::RegistryError;

use super::{
    super::AppState,
    payload::CredentialLimits,
};

/// The limits of the browser session or token that `credential` carries.
/// Without a password, a new token is held to them.
pub(super) async fn credential_limits(
    state: &AppState,
    credential: Option<&str>,
) -> Result<CredentialLimits, RegistryError> {
    let unsupported = || RegistryError::Unauthenticated {
        resource: "token creation without a password from this credential".to_string(),
    };
    let raw = credential.ok_or_else(unsupported)?;
    if let Some(limits) = state.inner.identity.oidc.session_limits(raw) {
        let writes_until = limits.writes_until.ok_or_else(unsupported)?;
        return Ok(CredentialLimits {
            cidr_whitelist: Vec::new(),
            expires_at: Some(unix_seconds_as_millis(limits.expires)),
            writes_until: Some(unix_seconds_as_millis(writes_until)),
        });
    }
    let record =
        state.inner.identity.auth.tokens.lookup_record(raw).await?.ok_or_else(unsupported)?;
    Ok(CredentialLimits {
        cidr_whitelist: record.cidr_whitelist,
        expires_at: record.expires_at,
        writes_until: record.expires_at,
    })
}

/// `seconds` since the Unix epoch as milliseconds. A time out of range
/// becomes the nearest one in range, so it never reads as no limit.
fn unix_seconds_as_millis(seconds: i64) -> u64 {
    const MILLIS_PER_SECOND: u64 = 1_000;
    u64::try_from(seconds).unwrap_or(0).saturating_mul(MILLIS_PER_SECOND)
}
