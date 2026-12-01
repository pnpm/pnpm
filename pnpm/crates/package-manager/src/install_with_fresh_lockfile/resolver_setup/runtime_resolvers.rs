use super::ResolverChainInputs;
use pnpm_engine_pm_yarn_resolver::YarnResolver;
use pnpm_engine_runtime_bun_resolver::BunResolver;
use pnpm_engine_runtime_deno_resolver::DenoResolver;
use pnpm_resolving_resolver_base::Resolver;
use pnpm_tool_registry_resolver::ToolRegistryResolver;
use std::sync::Arc;

pub(super) fn runtime_resolvers(
    inputs: &ResolverChainInputs<'_>,
    npm_resolver: &Arc<dyn Resolver>,
) -> Vec<Box<dyn Resolver>> {
    let (resolve, required) = inputs.config.tool_platforms();
    vec![
        Box::new(inputs.node_resolver()),
        Box::new(DenoResolver::new(
            Arc::clone(inputs.fetching.http_client),
            Arc::clone(npm_resolver),
        )),
        Box::new(
            BunResolver::new(Arc::clone(inputs.fetching.http_client), Arc::clone(npm_resolver))
                .with_mirror(inputs.config.tool_mirror(pnpm_config::Tool::Bun)),
        ),
        Box::new(YarnResolver::new(
            Arc::clone(inputs.fetching.http_client),
            pnpm_engine_pm_yarn_resolver::GitHubAuth::from_strict_ssl(inputs.config.tls.strict_ssl),
        )),
        // Last, so that a built-in tool's own resolver answers for its name.
        if let Some(resolver) = inputs.fetching.tool_resolver {
            Box::new(Arc::clone(resolver))
        } else {
            let resolver = ToolRegistryResolver::new(
                Arc::clone(inputs.fetching.http_client),
                pnpm_tool_registry_resolver::GitHubAuth::from_strict_ssl(
                    inputs.config.tls.strict_ssl,
                ),
            )
            .with_platforms(resolve, required)
            .with_variant_refresh(inputs.project.lockfile.is_some_and(|lockfile| {
                crate::fast_update_settings::platform_drift(lockfile, inputs.config).is_some()
            }));
            let resolver = if inputs.fetching.prefetch {
                let cache = Arc::clone(inputs.fetching.tarballs);
                resolver.with_download_cache(move |url, integrity, bytes| {
                    cache.insert_binary_download(url, integrity, bytes);
                })
            } else {
                resolver
            };
            Box::new(resolver)
        },
    ]
}
