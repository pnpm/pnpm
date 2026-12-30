use pnpm_config::Config;
use pnpm_network::{
    ForInstallsError,
    ThrottledClient,
};

/// The HTTP client for the registries `config` names.
pub fn install_http_client(config: &Config) -> Result<ThrottledClient, ForInstallsError> {
    ThrottledClient::for_installs(
        &config.proxy,
        &config.tls,
        &config.tls_by_uri,
        &config.network_settings(),
    )
    .map(|client| client.with_max_sockets_per_host(config.max_sockets))
}
