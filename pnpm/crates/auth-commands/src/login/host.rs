use std::{
    future::Future,
    io,
    path::Path,
};

use pnpm_network_web_auth::{
    Clock,
    EnterKeyListener,
    Host as WebAuthHost,
    OpenUrl,
    PromptError,
    PromptOtp,
    Sleep,
    StdinIsTty,
    StdoutIsTty,
    WebAuthFetch,
    WebAuthFetchError,
    WebAuthFetchOptions,
    WebAuthFetchResponse,
};

use super::prompt::{
    PromptInput,
    PromptPassword,
};
use crate::logout::{
    CredentialLock,
    FsLockCredentials,
    FsReadToString,
    FsRemove,
    FsWrite,
};

/// Production provider for `pnpm login`. The credential prompts and
/// `auth.ini` / `config.yaml` I/O are real; every OTP / web-authentication capability
/// delegates to [`pnpm_network_web_auth::Host`], the shared production
/// provider for that flow.
pub struct Host;

impl FsReadToString for Host {
    fn read_to_string(path: &Path) -> io::Result<String> {
        std::fs::read_to_string(path)
    }
}

impl FsWrite for Host {
    fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
        pnpm_fs::write_atomic_private(path, bytes)
    }
}

impl FsRemove for Host {
    fn remove(path: &Path) -> io::Result<()> {
        std::fs::remove_file(path)
    }
}

impl FsLockCredentials for Host {
    fn lock_credentials(path: &Path) -> io::Result<CredentialLock> {
        let mut name = path
            .file_name()
            .map(std::borrow::ToOwned::to_owned)
            .unwrap_or_default();
        name.push(".lock");
        let lock_path = path.with_file_name(name);
        // The credential file's parent may not exist yet: a first login into
        // a fresh `CARGO_HOME` writes into it, and the write creates the
        // directory, but the lock comes first.
        if let Some(parent) = lock_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)?;
        pnpm_fs::lock_file(&file, pnpm_fs::LockMode::Exclusive)?;
        Ok(CredentialLock::held(file))
    }
}

impl PromptInput for Host {
    fn prompt_input(message: &str) -> Result<String, dialoguer::Error> {
        #[cfg(not(target_family = "wasm"))]
        let result = dialoguer::Input::<String>::new()
            .with_prompt(message)
            .allow_empty(true)
            .interact_text();
        #[cfg(target_family = "wasm")]
        let result = pnpm_wasm_host::input(message, true).map_err(dialoguer::Error::IO);
        result
    }
}

impl PromptPassword for Host {
    fn prompt_password(message: &str) -> Result<String, dialoguer::Error> {
        // `allow_empty_password(true)` mirrors `@inquirer/prompts` `password`,
        // which returns an empty string on a bare Enter. Without it dialoguer
        // loops until non-empty, so pnpm's empty-password path
        // (`LOGIN_MISSING_CREDENTIALS`) would be unreachable.
        #[cfg(not(target_family = "wasm"))]
        let result = dialoguer::Password::new()
            .with_prompt(message)
            .allow_empty_password(true)
            .interact();
        #[cfg(target_family = "wasm")]
        let result = pnpm_wasm_host::password(message, true).map_err(dialoguer::Error::IO);
        result
    }
}

impl Clock for Host {
    fn now_ms() -> u64 {
        WebAuthHost::now_ms()
    }
}

impl Sleep for Host {
    fn sleep_ms(ms: u64) -> impl Future<Output = ()> {
        WebAuthHost::sleep_ms(ms)
    }
}

impl WebAuthFetch for Host {
    fn fetch(
        url: &str,
        options: &WebAuthFetchOptions,
    ) -> impl Future<Output = Result<WebAuthFetchResponse, WebAuthFetchError>> {
        WebAuthHost::fetch(url, options)
    }
}

impl StdinIsTty for Host {
    fn stdin_is_tty() -> bool {
        WebAuthHost::stdin_is_tty()
    }
}

impl StdoutIsTty for Host {
    fn stdout_is_tty() -> bool {
        WebAuthHost::stdout_is_tty()
    }
}

impl OpenUrl for Host {
    fn open_url(url: &str) -> io::Result<()> {
        WebAuthHost::open_url(url)
    }
}

impl EnterKeyListener for Host {
    type Handle = <WebAuthHost as EnterKeyListener>::Handle;
    fn listen() -> io::Result<Self::Handle> {
        WebAuthHost::listen()
    }
}

impl PromptOtp for Host {
    fn input(message: &str) -> impl Future<Output = Result<Option<String>, PromptError>> {
        WebAuthHost::input(message)
    }
}
