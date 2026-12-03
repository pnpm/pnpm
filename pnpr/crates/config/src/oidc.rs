use super::{
    null_default::deserialize_null_default,
    upstream::{
        Interval,
        parse_interval,
    },
};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    time::Duration,
};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OidcProvider {
    pub name: String,
    pub issuer: String,
    pub audience: String,
    pub login: Option<OidcLogin>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub workloads: Vec<OidcWorkload>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OidcLogin {
    #[serde(default)]
    pub client_secret: Option<crate::Secret>,
    #[serde(default)]
    pub users: Vec<OidcBinding>,
    /// Bind verified subjects through SCIM externalId.
    #[serde(default)]
    pub scim: bool,
    /// Team memberships a signed-in session gets from the groups its ID token
    /// lists.
    #[serde(default)]
    pub groups: Option<OidcGroups>,
    /// How long a session authenticates requests. Omitted ⇒
    /// [`Self::DEFAULT_SESSION_LIFETIME`].
    #[serde(
        default = "default_session_lifetime",
        deserialize_with = "deserialize_session_lifetime"
    )]
    pub session_lifetime: Duration,
}

impl OidcLogin {
    pub const DEFAULT_SESSION_LIFETIME: Duration = Duration::from_hours(30 * 24);
    /// The shortest configurable [`Self::session_lifetime`].
    pub const MIN_SESSION_LIFETIME: Duration = Duration::from_mins(1);
}

fn default_session_lifetime() -> Duration {
    OidcLogin::DEFAULT_SESSION_LIFETIME
}

fn deserialize_session_lifetime<'de, De>(deserializer: De) -> Result<Duration, De::Error>
where
    De: serde::Deserializer<'de>,
{
    let Interval(raw) = Interval::deserialize(deserializer)?;
    match parse_interval(&raw) {
        Some(lifetime) if lifetime >= OidcLogin::MIN_SESSION_LIFETIME => Ok(lifetime),
        _ => Err(serde::de::Error::custom(format!(
            "sessionLifetime {raw:?} is not an interval of at least 1m",
        ))),
    }
}

/// Which ID-token claim lists a user's groups, and which teams each group
/// grants. A membership lasts as long as the session that proved it.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OidcGroups {
    /// A claim holding a list of strings, or one string. Omitted ⇒ `groups`.
    #[serde(default = "default_groups_claim")]
    pub claim: String,
    pub teams: Vec<OidcTeamGrant>,
}

/// A session whose groups claim lists `group` is a member of the team
/// `team_id`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OidcTeamGrant {
    pub group: String,
    pub team_id: String,
}

fn default_groups_claim() -> String {
    "groups".to_string()
}

impl std::fmt::Debug for OidcLogin {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OidcLogin")
            .field("users", &self.users)
            .field("scim", &self.scim)
            .field("groups", &self.groups)
            .field("session_lifetime", &self.session_lifetime)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OidcBinding {
    pub subject: String,
    pub user_id: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub claims: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OidcWorkload {
    pub identity: OidcBinding,
    pub registry: String,
    pub packages: Vec<String>,
}
