use super::ResolverChainInputs;
use pnpm_engine_pm_yarn_resolver::YarnResolver;
use pnpm_engine_runtime_bun_resolver::BunResolver;
use pnpm_engine_runtime_deno_resolver::DenoResolver;
use pnpm_engine_runtime_rustup_resolver::RustupResolver;
use pnpm_resolving_resolver_base::{
    Resolver,
    VariantPlatforms,
};
use pnpm_tool_registry_resolver::ToolRegistryResolver;
use std::sync::Arc;

pub(super) fn runtime_resolvers(
    inputs: &ResolverChainInputs<'_>,
    npm_resolver: &Arc<dyn Resolver>,
) -> Vec<Box<dyn Resolver>> {
    let platforms = VariantPlatforms {
        resolve: inputs.config.tool_platforms().0,
        refresh: refreshes_variants(inputs),
        offline: inputs.config.offline,
    };
    let mut node_resolver = inputs.node_resolver();
    node_resolver.platforms = platforms.clone();
    vec![
        Box::new(node_resolver),
        Box::new(
            DenoResolver::new(Arc::clone(inputs.fetching.http_client), Arc::clone(npm_resolver))
                .with_platforms(platforms.clone()),
        ),
        Box::new(
            BunResolver::new(Arc::clone(inputs.fetching.http_client), Arc::clone(npm_resolver))
                .with_mirror(inputs.config.tool_mirror(pnpm_config::Tool::Bun))
                .with_platforms(platforms.clone())
                .with_cache_dir(inputs.config.cache_dir.clone())
                .with_retry_opts(inputs.config.retry_opts()),
        ),
        Box::new(
            RustupResolver::new(Arc::clone(inputs.fetching.http_client))
                .with_mirror(inputs.config.tool_mirror(pnpm_config::Tool::Rust))
                .with_platforms(platforms),
        ),
        Box::new(YarnResolver::new(
            Arc::clone(inputs.fetching.http_client),
            pnpm_engine_pm_yarn_resolver::GitHubAuth::from_strict_ssl(inputs.config.tls.strict_ssl),
        )),
        // Last, so that a built-in tool's own resolver answers for its name.
        tool_registry_resolver(inputs),
    ]
}

/// Whether the lockfile records runtime and tool downloads for other
/// platforms than the ones this install resolves for.
fn refreshes_variants(inputs: &ResolverChainInputs<'_>) -> bool {
    inputs.project.lockfile.is_some_and(|lockfile| {
        crate::fast_update_settings::platform_drift(lockfile, inputs.config).is_some()
    })
}

fn tool_registry_resolver(inputs: &ResolverChainInputs<'_>) -> Box<dyn Resolver> {
    let refresh_variants = refreshes_variants(inputs);
    let changed_release_tools = inputs.project.lockfile
        .map(|lockfile| crate::fast_update_settings::changed_release_tools(lockfile, inputs.config))
        .unwrap_or_default();
    if let Some(resolver) = inputs.fetching.tool_resolver {
        let resolver = ToolRegistryResolver::clone(resolver)
            .with_variant_refresh(refresh_variants)
            .with_changed_release_tools(changed_release_tools);
        return Box::new(resolver);
    }
    let (resolve, required) = inputs.config.tool_platforms();
    let resolver = ToolRegistryResolver::new(
        Arc::clone(inputs.fetching.http_client),
        pnpm_tool_registry_resolver::GitHubAuth::from_strict_ssl(inputs.config.tls.strict_ssl),
    )
    .with_platforms(resolve, required)
    .with_variant_refresh(refresh_variants)
    .with_release_tools(inputs.config.gh_release_tools.clone().unwrap_or_default())
    .with_changed_release_tools(changed_release_tools);
    let resolver = if inputs.fetching.prefetch {
        let cache = Arc::clone(inputs.fetching.tarballs);
        resolver.with_download_cache(move |url, integrity, bytes| {
            cache.insert_binary_download(url, integrity, bytes);
        })
    } else {
        resolver
    };
    Box::new(resolver)
}
