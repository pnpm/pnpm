    use super::{
        BTreeMap,
        CacheKeyInputs,
        CachePolicyInputs,
        SupportedArchitectures,
        create_cache_key,
    };
    use pnpm_package_is_installable::ArchitectureAxes;

    fn cache_key_for(axes: &SupportedArchitectures) -> String {
        let pkgs = vec!["node@runtime:22.0.0".to_string()];
        let registries = BTreeMap::new();
        create_cache_key(&CacheKeyInputs {
            pkgs: &pkgs,
            registries: &registries,
            allow_build: &[],
            supported_architectures: Some(axes),
            engine: None,
            release_tools: None,
            policy: CachePolicyInputs::default(),
        })
    }

    /// Two axis orders that pick different runtime archives must not
    /// share a cache key: when this machine is none of the platforms
    /// the axes name, the install takes the first value of each axis.
    #[test]
    fn cache_key_tells_apart_axis_orders_that_pick_different_runtime_archives() {
        let first = cache_key_for(&SupportedArchitectures::Axes(ArchitectureAxes {
            os: Some(vec!["darwin".to_string(), "freebsd".to_string()]),
            cpu: Some(vec!["arm64".to_string(), "ppc64".to_string()]),
            libc: None,
        }));
        let reordered = cache_key_for(&SupportedArchitectures::Axes(ArchitectureAxes {
            os: Some(vec!["freebsd".to_string(), "darwin".to_string()]),
            cpu: Some(vec!["ppc64".to_string(), "arm64".to_string()]),
            libc: None,
        }));
        assert_ne!(first, reordered);
    }
