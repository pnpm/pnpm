#[cfg(not(target_family = "wasm"))]
pub(crate) fn confirm(message: &str, default: Option<bool>) -> dialoguer::Result<bool> {
    let prompt = dialoguer::Confirm::new().with_prompt(message);
    let prompt = match default {
        Some(default) => prompt.default(default),
        None => prompt,
    };
    prompt.interact()
}

#[cfg(target_family = "wasm")]
pub(crate) fn confirm(message: &str, default: Option<bool>) -> dialoguer::Result<bool> {
    pnpm_wasm_host::confirm(message, default).map_err(dialoguer::Error::IO)
}

#[cfg(not(target_family = "wasm"))]
#[expect(clippy::unnecessary_wraps, reason = "the wasm twin asks the host, which can fail")]
pub(crate) fn stdin_is_terminal() -> std::io::Result<bool> {
    use std::io::IsTerminal;
    Ok(std::io::stdin().is_terminal())
}

#[cfg(target_family = "wasm")]
pub(crate) use pnpm_wasm_host::stdin_is_terminal;

/// Whether the process may open an interactive prompt on the terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PromptAvailability {
    Available,
    Unavailable,
}

impl PromptAvailability {
    pub(crate) fn detect(ci: bool) -> Self {
        if !ci && !pnpm_config::is_ci() && stdin_is_terminal().unwrap_or(false) {
            Self::Available
        } else {
            Self::Unavailable
        }
    }

    pub(crate) fn is_available(self) -> bool {
        match self {
            Self::Available => true,
            Self::Unavailable => false,
        }
    }
}

#[cfg(test)]
mod tests;
