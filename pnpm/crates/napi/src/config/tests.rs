use super::{
    ConfigOverlay,
    NoProxyOverlay,
    ProxyOverlay,
    TlsOverlay,
    build_config,
    cache_key,
    config_cache,
    intern_config,
    overlay::{
        overlay_default_registry,
        pin_unkeyed_header,
    },
};
use pnpm_network::NoProxySetting;
use std::{
    collections::{
        BTreeMap,
        HashSet,
    },
    path::Path,
    sync::{
        Arc,
        Barrier,
    },
    thread,
};

#[test]
fn a_global_store_overlay_keeps_project_state_local() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("pnpm-workspace.yaml"), "virtualStoreDir: custom-store\n")
        .unwrap();
    let shared_store = root.path().join("shared-store");
    let overlay = ConfigOverlay {
        enable_global_virtual_store: Some(true),
        global_virtual_store_dir: Some(shared_store.clone()),
        ..ConfigOverlay::default()
    };

    let config = build_config(root.path(), &overlay).unwrap();

    assert_eq!(config.install_state_dir, root.path().join("node_modules/.pnpm"));
    assert_eq!(config.virtual_store_dir(), shared_store);
}

#[test]
fn embedded_registry_alias_keeps_routes_and_credentials_together() {
    let root = tempfile::tempdir().unwrap();
    for credential_key in ["", "//registry.npmjs.com/", "//registry.npmjs.org/"] {
        let overlay = ConfigOverlay {
            registry: Some("https://registry.npmjs.com".to_string()),
            registries: Some(BTreeMap::from([(
                "@org".to_string(),
                "https://registry.npmjs.com/".to_string(),
            )])),
            auth_header_by_uri: Some(BTreeMap::from([(
                credential_key.to_string(),
                "Bearer host-secret".to_string(),
            )])),
            ..ConfigOverlay::default()
        };
        let config = build_config(root.path(), &overlay).unwrap();
        assert_eq!(config.registry, "https://registry.npmjs.org/");
        assert_eq!(config.registries_by_scope["default"], "https://registry.npmjs.org/");
        assert_eq!(config.registries_by_scope["@org"], "https://registry.npmjs.org/");
        assert_eq!(
            config.auth_headers.for_url(&config.registry),
            Some("Bearer host-secret".to_string()),
        );
        let original_header =
            (credential_key == "//registry.npmjs.com/").then(|| "Bearer host-secret".to_string());
        assert_eq!(
            config.auth_headers.for_url("https://registry.npmjs.com/custom/pkg.tgz"),
            original_header,
        );
    }
}

#[test]
fn concurrent_publication_retains_one_interned_config() {
    const CALLER_COUNT: usize = 32;
    let temp_dir = tempfile::tempdir().expect("create temporary config directory");
    let overlay = ConfigOverlay::default();
    let key = cache_key(temp_dir.path(), &overlay);
    assert!(!config_cache().contains_key(&key));

    let configs = (0..CALLER_COUNT)
        .map(|_| build_config(temp_dir.path(), &overlay).expect("build config"))
        .collect::<Vec<_>>();
    let publish = Arc::new(Barrier::new(CALLER_COUNT));

    let mut handles = Vec::with_capacity(CALLER_COUNT);
    for config in configs {
        let publish = Arc::clone(&publish);
        handles.push(thread::spawn(move || {
            publish.wait();
            std::ptr::from_ref(intern_config(key, config)).addr()
        }));
    }

    let config_addresses = handles
        .into_iter()
        .map(|handle| handle.join().expect("config thread should not panic"))
        .collect::<HashSet<_>>();

    assert_eq!(config_addresses.len(), 1);
    let cached_address = config_cache()
        .get(&key)
        .map(|config| std::ptr::from_ref(*config).addr())
        .expect("config should be retained in cache");
    assert_eq!(config_addresses.iter().next().copied(), Some(cached_address));
}

/// Two independently constructed overlays with identical map contents must
/// produce the same cache key. If the map fields were `HashMap` (random
/// per-instance iteration order) their `Debug` output would differ, the intern
/// cache would miss every call, and a fresh `Config` would leak each time.
#[test]
fn cache_key_is_stable_across_equal_overlays_with_map_fields() {
    let build = || {
        let allow_builds = BTreeMap::from([("a".to_string(), true), ("b".to_string(), false)]);
        let auth_header_by_uri = BTreeMap::from([
            ("//r1/".to_string(), "Bearer x".to_string()),
            ("//r2/".to_string(), "Bearer y".to_string()),
        ]);
        ConfigOverlay {
            allow_builds: Some(allow_builds),
            auth_header_by_uri: Some(auth_header_by_uri),
            ..ConfigOverlay::default()
        }
    };
    let dir = Path::new("/pnpm-napi-cache-key-test-does-not-exist");
    assert_eq!(cache_key(dir, &build()), cache_key(dir, &build()));
}

#[test]
fn unkeyed_header_pins_to_the_registry_the_same_overlay_declared() {
    let overlay = ConfigOverlay {
        registries: Some(BTreeMap::from([(
            "default".to_string(),
            "https://trusted.example.com/".to_string(),
        )])),
        ..ConfigOverlay::default()
    };
    let headers = BTreeMap::from([(String::new(), "Bearer host-secret".to_string())]);

    let by_uri = pin_unkeyed_header(&headers, &overlay_default_registry(&overlay));

    assert_eq!(
        by_uri.get("//trusted.example.com/").map(String::as_str),
        Some("Bearer host-secret"),
    );
    assert_eq!(by_uri.len(), 1);
}

/// An overlay that declares no registry of its own gets the npmjs default,
/// mirroring how a `.npmrc` without a `registry=` pins its unscoped
/// credentials.
#[test]
fn unkeyed_header_falls_back_to_npmjs_when_the_overlay_declares_no_registry() {
    let headers = BTreeMap::from([(String::new(), "Bearer host-secret".to_string())]);

    let by_uri = pin_unkeyed_header(&headers, &overlay_default_registry(&ConfigOverlay::default()));

    assert_eq!(by_uri.get("//registry.npmjs.org/").map(String::as_str), Some("Bearer host-secret"));
}

/// A default registry that is not a parseable URL leaves the unkeyed header
/// nowhere safe to go, so it is dropped rather than keyed at `""`, where it
/// would match every lookup.
#[test]
fn unkeyed_header_is_dropped_when_the_default_registry_is_unparsable() {
    let overlay =
        ConfigOverlay { registry: Some("not-a-url".to_string()), ..ConfigOverlay::default() };
    let headers = BTreeMap::from([(String::new(), "Bearer host-secret".to_string())]);

    let by_uri = pin_unkeyed_header(&headers, &overlay_default_registry(&overlay));

    assert!(by_uri.is_empty(), "{by_uri:?} should not carry the unkeyed header");
}

/// "Explicit wins" has to survive a host key spelled without the trailing
/// slash: left un-normalized it would stay a separate entry here and only
/// collide once `AuthHeaders` canonicalizes, letting map order pick the
/// winner.
#[test]
fn an_explicit_key_missing_its_trailing_slash_still_wins() {
    let overlay = ConfigOverlay {
        registry: Some("https://trusted.example.com/".to_string()),
        ..ConfigOverlay::default()
    };
    let headers = BTreeMap::from([
        (String::new(), "Bearer unkeyed".to_string()),
        ("//trusted.example.com".to_string(), "Bearer explicit".to_string()),
    ]);

    let by_uri = pin_unkeyed_header(&headers, &overlay_default_registry(&overlay));

    assert_eq!(by_uri.get("//trusted.example.com/").map(String::as_str), Some("Bearer explicit"));
    assert_eq!(by_uri.len(), 1);
}

#[test]
fn a_header_the_host_keyed_explicitly_wins_over_the_unkeyed_one() {
    let overlay = ConfigOverlay {
        registry: Some("https://trusted.example.com/".to_string()),
        ..ConfigOverlay::default()
    };
    let headers = BTreeMap::from([
        (String::new(), "Bearer unkeyed".to_string()),
        ("//trusted.example.com/".to_string(), "Bearer explicit".to_string()),
    ]);

    let by_uri = pin_unkeyed_header(&headers, &overlay_default_registry(&overlay));

    assert_eq!(by_uri.get("//trusted.example.com/").map(String::as_str), Some("Bearer explicit"));
}

#[test]
fn an_overlay_sets_project_scoped_optional_peers() {
    let root = tempfile::tempdir().unwrap();
    let overlay =
        ConfigOverlay { project_scoped_optional_peers: Some(true), ..ConfigOverlay::default() };

    assert!(build_config(root.path(), &overlay).unwrap().project_scoped_optional_peers);
    assert!(
        !build_config(root.path(), &ConfigOverlay::default()).unwrap()
            .project_scoped_optional_peers,
    );
}

#[test]
fn a_partial_network_overlay_keeps_the_resolved_tls_and_proxy_settings() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join(".npmrc"),
        "strict-ssl=false\nhttps-proxy=http://proxy.test:8080\n",
    )
    .unwrap();
    let overlay = ConfigOverlay {
        proxy: Some(ProxyOverlay {
            no_proxy: Some(NoProxyOverlay::Set(NoProxySetting::Bypass)),
            ..ProxyOverlay::default()
        }),
        tls: Some(TlsOverlay {
            local_address: Some("127.0.0.1".parse().unwrap()),
            ..TlsOverlay::default()
        }),
        ..ConfigOverlay::default()
    };

    let config = build_config(root.path(), &overlay).unwrap();

    assert_eq!(config.tls.strict_ssl, Some(false));
    assert_eq!(config.tls.local_address, Some("127.0.0.1".parse().unwrap()));
    assert_eq!(config.proxy.https_proxy.as_deref(), Some("http://proxy.test:8080"));
    assert_eq!(config.proxy.no_proxy, Some(NoProxySetting::Bypass));
}

#[test]
fn an_overlay_no_proxy_of_none_drops_the_resolved_bypass_rules() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join(".npmrc"), "no-proxy=localhost\n").unwrap();
    let overlay = ConfigOverlay {
        proxy: Some(ProxyOverlay {
            no_proxy: Some(NoProxyOverlay::Clear),
            ..ProxyOverlay::default()
        }),
        ..ConfigOverlay::default()
    };

    assert_eq!(build_config(root.path(), &overlay).unwrap().proxy.no_proxy, None);
}
