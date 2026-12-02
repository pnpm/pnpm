use crate::{
    Config,
    InstalledToolchain,
    RustToolchainError,
    ThrottledClient,
    ToolchainRequest,
    finish_install,
    install,
    installed_after_failed_fetch,
    installed_without_download,
    manifest,
    refuse_older_release,
    toolchains_dir,
};
use pnpm_reporter::Reporter;
use std::{
    future::Future,
    time::Duration,
};

const TOOLCHAIN_DOWNLOAD_TIMEOUT: Duration = Duration::from_mins(15);

#[derive(Clone, Copy)]
pub(crate) struct DownloadDeadline {
    at: tokio::time::Instant,
    timeout: Duration,
}

impl DownloadDeadline {
    pub(crate) fn after(timeout: Duration) -> Self {
        Self { at: tokio::time::Instant::now() + timeout, timeout }
    }
}

pub(crate) async fn with_download_deadline<Output>(
    url: &str,
    deadline: DownloadDeadline,
    request: impl Future<Output = Result<Output, RustToolchainError>>,
) -> Result<Output, RustToolchainError> {
    match tokio::time::timeout_at(deadline.at, request).await {
        Ok(result) => result,
        Err(_) => Err(RustToolchainError::DownloadTimedOut {
            url: url.to_string(),
            timeout: deadline.timeout,
        }),
    }
}

pub(crate) async fn install_for_host<Reporter: self::Reporter>(
    config: &Config,
    client: &ThrottledClient,
    request: &ToolchainRequest,
    host: &str,
) -> Result<InstalledToolchain, RustToolchainError> {
    install_for_host_with_timeout::<Reporter>(
        config,
        client,
        request,
        host,
        TOOLCHAIN_DOWNLOAD_TIMEOUT,
    )
    .await
}

pub(crate) async fn install_for_host_with_timeout<Reporter: self::Reporter>(
    config: &Config,
    client: &ThrottledClient,
    request: &ToolchainRequest,
    host: &str,
    download_timeout: Duration,
) -> Result<InstalledToolchain, RustToolchainError> {
    let toolchains = toolchains_dir(config);
    if let Some(dir) = installed_without_download(config, &toolchains, host, request) {
        return Ok(InstalledToolchain { dir });
    }
    if config.offline {
        return Err(RustToolchainError::Offline { channel: request.channel.to_string() });
    }
    let server = manifest::dist_server(config);
    let download_deadline = DownloadDeadline::after(download_timeout);
    let manifest = match fetch_manifest(config, client, server, request, download_deadline).await {
        Ok(manifest) => manifest,
        Err(error) => {
            return installed_after_failed_fetch::<Reporter>(&toolchains, host, request, error);
        }
    };
    let pinned = manifest.pinned(&request.channel)?;
    refuse_older_release(&toolchains, host, request, &pinned)?;
    let dir = install::toolchain_dir(&toolchains, &pinned, host, request);
    if !dir.is_dir() {
        let archives = manifest.archives(server, &pinned, host, request)?;
        match install::install::<Reporter>(
            config,
            client,
            &pinned,
            host,
            &archives,
            &dir,
            download_deadline,
        )
        .await
        {
            Ok(()) => {}
            Err(error @ RustToolchainError::DownloadTimedOut { .. }) => {
                return installed_after_failed_fetch::<Reporter>(&toolchains, host, request, error);
            }
            Err(error) => return Err(error),
        }
    }
    Ok(finish_install(&toolchains, host, request, &pinned, dir))
}

async fn fetch_manifest(
    config: &Config,
    client: &ThrottledClient,
    server: &str,
    request: &ToolchainRequest,
    deadline: DownloadDeadline,
) -> Result<manifest::Manifest, RustToolchainError> {
    let url = format!("{server}/{}", request.channel.manifest_path());
    with_download_deadline(
        &url,
        deadline,
        manifest::fetch(config, client, server, &request.channel),
    )
    .await
}
