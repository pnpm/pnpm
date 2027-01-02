use pnpm_network::redact_and_sanitize;
use pnpm_reporter::{
    FatalErrorLog,
    LogLevel,
    RemediationHint,
    SkippedOptionalParent,
};
use pnpm_resolving_deps_resolver::DependencyResolutionError;
use std::{
    path::Path,
    sync::{
        Mutex,
        PoisonError,
    },
};

static PREFIX: Mutex<String> = Mutex::new(String::new());

pub(crate) fn set_prefix(directory: &Path) {
    let directory = dunce::canonicalize(directory).unwrap_or_else(|_| directory.to_path_buf());
    *PREFIX.lock().unwrap_or_else(PoisonError::into_inner) = directory.display().to_string();
}

pub(crate) fn error_log(error: &miette::Report) -> FatalErrorLog {
    let context = error.chain().find_map(|cause| cause.downcast_ref::<DependencyResolutionError>());
    let code = error.code().map(|code| code.to_string());
    FatalErrorLog {
        name: "pnpm",
        level: LogLevel::Error,
        hint: code.as_deref().and_then(remediation_hint),
        code,
        message: match context {
            Some(context) => context.to_string(),
            None => pnpm_diagnostics::collapsed_message(error.as_ref()),
        },
        prefix: match context {
            Some(context) => context.prefix.clone(),
            None => PREFIX
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
        },
        pkgs_stack: context
            .map(|context| {
                context.parents
                    .iter()
                    .map(|parent| SkippedOptionalParent {
                        id: redact_and_sanitize(&parent.id),
                        name: redact_and_sanitize(&parent.name),
                        version: redact_and_sanitize(&parent.version),
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

// Diagnostic help can include registry data or private paths. Keep hints static
// so both JSON error formats can include them without copying that data.
pub(crate) fn remediation_hint(code: &str) -> Option<RemediationHint> {
    match code {
        "ERR_PNPM_OUTDATED_LOCKFILE"
        | "ERR_PNPM_FROZEN_LOCKFILE_WITH_OUTDATED_LOCKFILE"
        | "ERR_PNPM_PACKAGE_MANAGER_NO_IMPORTER"
        | "ERR_PNPM_INCONSISTENT_PATCH_HASH"
        | "ERR_PNPM_UNCHECKABLE_PATCH_HASH"
        | "ERR_PNPM_LOCKFILE_CONFIG_MISMATCH" => Some(RemediationHint::UpdateLockfile(
            "Regenerate the lockfile locally and review the changes before retrying.",
        )),
        "ERR_PNPM_NO_MATCHING_VERSION" => Some(RemediationHint::CheckVersion(
            "Compare the requested version and any overrides with the versions in the configured registry.",
        )),
        "ERR_PNPM_NO_OFFLINE_META" => Some(RemediationHint::FetchMetadata(
            "If network access is allowed, disable offline mode to fetch the missing metadata. For pnpm install and pnpm add, retry with --no-offline.",
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
