use super::IgnoredHookWarnings;
use pnpm_hooks::{
    IgnoredHook,
    PnpmfileHooks,
};
use pnpm_network::redact_and_sanitize;
use pnpm_reporter::{
    LogEvent,
    LogLevel,
    PnpmLog,
    Reporter,
};
use std::{
    path::PathBuf,
    sync::Arc,
};

pub(super) async fn check<Reporter: self::Reporter>(
    pnpmfiles: &[PathBuf],
    hooks: &[Arc<dyn PnpmfileHooks>],
    prefix: &str,
    warnings: IgnoredHookWarnings,
) -> miette::Result<()> {
    let mut filter_log = Vec::new();
    let mut import_package = Vec::new();
    for (pnpmfile, hook) in pnpmfiles.iter().zip(hooks) {
        let defined = hook
            .ignored_hooks()
            .await
            .map_err(|error| miette::miette!(code = "ERR_PNPM_PNPMFILE_FAIL", "{error}"))?;
        for name in defined {
            let path = redact_and_sanitize(&pnpmfile.to_string_lossy());
            match name {
                IgnoredHook::FilterLog => filter_log.push(path),
                IgnoredHook::ImportPackage => import_package.push(path),
            }
        }
    }
    if !filter_log.is_empty() {
        let files = filter_log.join(", ");
        miette::bail!(
            code = "ERR_PNPM_FILTER_LOG_REMOVED",
            "Remove the filterLog hook from {files}. Use the loglevel setting to control how much pnpm reports.",
        );
    }
    if warnings == IgnoredHookWarnings::Emit && !import_package.is_empty() {
        let files = import_package.join(", ");
        let message = format!(
            "The pnpmfile importPackage hook (defined in {files}) is ignored. Use the packageImportMethod setting to choose how packages are written to node_modules.",
        );
        let warning = PnpmLog { level: LogLevel::Warn, message, prefix: prefix.to_string() };
        Reporter::emit(&LogEvent::Pnpm(warning));
    }
    Ok(())
}
