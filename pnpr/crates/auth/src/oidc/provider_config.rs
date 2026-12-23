use super::{
    Provider,
    invalid_config,
    provider_metadata::MetadataCache,
};
use pnpr_config::oidc::OidcProvider;
use pnpr_error::Result;
use std::collections::{
    HashMap,
    HashSet,
};
use tokio::sync::Mutex as AsyncMutex;
use url::Url;

pub(super) fn validate_provider(config: &OidcProvider) -> Result<()> {
    if config.name.is_empty()
        || config.name.len() > 64
        || !config.name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        || config.audience.is_empty()
    {
        return Err(invalid_config(
            "OIDC providers require a name (letters, digits, '-' or '_') and audience".to_owned(),
        ));
    }
    secure_url(&config.issuer)?;
    let mut subjects = HashSet::new();
    for binding in config.login
        .iter()
        .flat_map(|login| &login.users)
        .chain(config.workloads.iter().map(|workload| &workload.identity))
    {
        crate::validation::validate_username(&binding.user_id)
            .map_err(|_| invalid_config("invalid OIDC user_id".to_owned()))?;
        if binding.subject.is_empty() || !subjects.insert(&binding.subject) {
            return Err(invalid_config(
                "OIDC subjects must be nonempty and unique within each provider".to_owned(),
            ));
        }
    }
    validate_login_bindings(config)?;
    Ok(())
}

fn validate_login_bindings(config: &OidcProvider) -> Result<()> {
    if config.login
        .as_ref()
        .is_some_and(|login| login.users.is_empty() && !login.scim)
        || (config.login.is_none() && config.workloads.is_empty())
    {
        return Err(invalid_config(
            "OIDC providers require explicit user or workload bindings".to_owned(),
        ));
    }
    if config.login
        .as_ref()
        .is_some_and(|login| login.scim && !login.users.is_empty())
    {
        return Err(invalid_config("OIDC login must choose scim or users bindings".to_owned()));
    }
    if let Some(login) = &config.login
        && let Some(secret) = &login.client_secret
        && secret.trim().is_empty()
    {
        return Err(invalid_config("OIDC client secret cannot be empty".to_owned()));
    }
    Ok(())
}

pub(super) fn secure_url(raw: &str) -> Result<()> {
    let url = Url::parse(raw).map_err(|_| invalid_config("invalid OIDC URL".to_owned()))?;
    let secure = url.scheme() == "https";
    #[cfg(test)]
    let secure = secure || (url.scheme() == "http" && url.host_str() == Some("127.0.0.1"));
    if !secure
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid_config(
            "OIDC URLs require HTTPS without credentials, query, or fragment".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn build_providers(
    configs: &[OidcProvider],
    public_url: &str,
) -> Result<HashMap<String, Provider>> {
    let mut providers = HashMap::new();
    for config in configs {
        validate_provider(config)?;
        if providers
            .insert(
                config.name.clone(),
                Provider {
                    config: config.clone(),
                    metadata: AsyncMutex::new(MetadataCache::default()),
                    refresh: AsyncMutex::new(()),
                },
            )
            .is_some()
        {
            return Err(invalid_config("duplicate OIDC provider name".to_owned()));
        }
        if config.login.is_some() {
            secure_url(public_url)?;
            let url = Url::parse(public_url)
                .map_err(|_| invalid_config("invalid public URL".to_owned()))?;
            if url.path() != "/" && !url.path().is_empty() {
                return Err(invalid_config(
                    "OIDC login requires --public-url at the origin root".to_owned(),
                ));
            }
        }
    }
    Ok(providers)
}
