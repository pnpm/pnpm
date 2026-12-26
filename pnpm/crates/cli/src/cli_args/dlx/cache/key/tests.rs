use super::{
    CacheKeyInputs,
    CachePolicyInputs,
    architecture_key_inputs,
    create_cache_key,
};
use pnpm_package_is_installable::{
    ArchitectureAxes,
    SupportedArchitectures,
};
use serde_json::json;
use std::collections::BTreeMap;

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
        pnpmfiles: &[],
        policy: CachePolicyInputs::default(),
    })
}

/// Two axis orders that pick different runtime archives must not
/// share a cache key: an axis takes the first value it names when
/// its list names neither the host nor `current`, so the first value
/// of an axis can decide the runtime archive.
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

/// The axes arm carries a format marker, so a key the order-preserving
/// format writes for already-sorted axes never matches an entry the
/// sorted-axes format wrote for the same axes.
#[test]
fn axes_arm_carries_a_format_marker() {
    let inputs = architecture_key_inputs(Some(&SupportedArchitectures::Axes(ArchitectureAxes {
        os: Some(vec!["darwin".to_string(), "freebsd".to_string()]),
        cpu: None,
        libc: None,
    })));
    assert_eq!(inputs.len(), 1);
    assert_ne!(inputs[0], json!({ "supportedArchitectures": { "os": ["darwin", "freebsd"] } }));
}
