use pnpm_config::Config;
use pnpm_hooks::{
    AdvisoryLevel,
    PnpmfileHooks,
};
use pnpm_lockfile::{
    Lockfile,
    LockfileResolution,
    PackageKey,
};
use pnpm_package_manifest::DependencyGroup;
use pnpm_reporter::Reporter;
use serde_json::{
    Value,
    json,
};
use std::collections::HashMap;

pub(crate) async fn scan<ReporterImpl: Reporter>(
    hook: Option<&dyn PnpmfileHooks>,
    lockfile: &Lockfile,
    config: &Config,
    can_prompt: bool,
) -> Result<(), String> {
    let Some(hook) = hook else { return Ok(()) };
    if !hook.has_scanner().await.map_err(|error| error.to_string())? {
        return Ok(());
    }
    let packages = scanner_packages(lockfile, config)?;
    let advisories = hook.scan_packages(&packages).await.map_err(|error| error.to_string())?;
    if advisories.is_empty() {
        return Ok(());
    }
    let mut fatal = false;
    let mut messages = Vec::new();
    for advisory in advisories {
        let level = match advisory.level {
            AdvisoryLevel::Fatal => {
                fatal = true;
                "fatal"
            }
            AdvisoryLevel::Warn => "warn",
        };
        let mut message = format!("[{level}] {}", advisory.package);
        for detail in [advisory.description, advisory.url].into_iter().flatten() {
            message.push(' ');
            message.push_str(&detail);
        }
        messages.push(pnpm_network::redact_and_sanitize(&message));
    }
    let report = messages.join("\n");
    if !fatal
        && can_prompt
        && crate::minimum_release_age::confirm_install::<ReporterImpl>(&format!(
            "{report}\nContinue with the installation?",
        ))
        .await
        .map_err(|error| error.to_string())?
    {
        return Ok(());
    }
    Err(format!("Security scanner blocked installation.\n{report}"))
}

fn requested_ranges(lockfile: &Lockfile) -> HashMap<PackageKey, &str> {
    let mut ranges = HashMap::new();
    for importer in lockfile.importers.values() {
        for (alias, spec) in importer.dependencies_by_groups([
            DependencyGroup::Prod,
            DependencyGroup::Dev,
            DependencyGroup::Optional,
        ]) {
            let Some(key) = spec.version.resolved_key(alias) else { continue };
            let range = spec.specifier.as_str();
            ranges
                .entry(key.without_peer())
                .and_modify(|prior: &mut &str| *prior = (*prior).min(range))
                .or_insert(range);
        }
    }
    ranges
}

fn scanner_packages(lockfile: &Lockfile, config: &Config) -> Result<Value, String> {
    let ranges = requested_ranges(lockfile);
    let mut packages = Vec::new();
    for (key, metadata) in lockfile.packages.iter().flatten() {
        let version = key.suffix
            .registry_qualified()
            .map(|(_, version)| version.to_string())
            .unwrap_or_else(|| key.suffix.to_string());
        let tarball = match &metadata.resolution {
            LockfileResolution::Tarball(source) => source.tarball.as_str().into(),
            resolution @ LockfileResolution::Registry(_) => {
                pnpm_deps_restorer::tarball_url_and_integrity(resolution, key, config)
                    .map_err(|error| {
                        pnpm_network::redact_and_sanitize(&format!(
                            "Cannot scan {}: {error}",
                            key.name,
                        ))
                    })?
                    .0
            }
            _ => "".into(),
        };
        packages.push(json!({
            "name": key.name,
            "version": scanner_specifier(&version),
            "requestedRange": scanner_specifier(ranges.get(key).copied().unwrap_or(&version)),
            "tarball": scanner_specifier(&tarball),
        }));
    }
    Ok(Value::Array(packages))
}

fn scanner_specifier(specifier: &str) -> String {
    let sanitized = pnpm_network::redact_and_sanitize(specifier);
    if sanitized.contains("://")
        && let Some((base, query)) = sanitized.split_once('?')
    {
        return query
            .split_once('#')
            .map(|(_, fragment)| format!("{base}#{fragment}"))
            .unwrap_or_else(|| base.to_owned());
    }
    sanitized
}

#[cfg(test)]
mod tests;
