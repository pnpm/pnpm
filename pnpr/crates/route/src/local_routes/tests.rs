use crate::RouteContext;
use pnpr_config::Config;
use pnpr_fixtures::MockConfigPresets;
use std::path::PathBuf;

#[test]
fn local_package_uses_the_serving_path() {
    let mut config = Config::proxy("127.0.0.1:7677".parse().unwrap(), PathBuf::from("unused"));
    config.http.public_url = Some("https://registry.example/base".to_string());
    let context = RouteContext::from_config(&config);
    for (path, package) in [
        ("cargo/index/wi/dg/widget", "widget"),
        ("cargo/~internal/index/1/a", "a"),
        ("pypi/simple/Some_Project/", "some-project"),
        ("pypi/~internal/files/some-project/archive.whl.metadata", "some-project"),
        (
            "maven/org/apache/commons/commons-lang3/maven-metadata.xml",
            "org.apache.commons/commons-lang3",
        ),
        ("maven/com/lib-SNAPSHOT/maven-metadata.xml", "com/lib-SNAPSHOT"),
        (
            "maven/~internal/com/example/my-lib/1.0.0-SNAPSHOT/maven-metadata.xml.sha1",
            "com.example/my-lib",
        ),
        ("maven/com/example/my-lib/1.0.0/my-lib-1.0.0.jar", "com.example/my-lib"),
        ("npm/widget", "widget"),
        ("npm/~internal/widget/-/widget-1.0.0.tgz?download=1", "widget"),
        ("npm/@scope/widget", "@scope/widget"),
        ("npm/~internal/@scope%2Fwidget@1.0.0+r0", "@scope/widget"),
        ("npm/~internal/@scope/widget/-/widget-1.0.0.tgz", "@scope/widget"),
    ] {
        let url = format!("{}/{path}", config.http.public_url());
        assert_eq!(context.local_package(&url).as_deref(), Some(package), "{url}");
    }
    assert_eq!(context.local_package("https://registry.example/base-other/npm/widget"), None);
    assert_eq!(context.local_package("https://other.example/base/npm/widget"), None);
}

#[test]
fn maven_local_package_disambiguates_snapshot_artifact_id_when_hosted() {
    use indexmap::IndexMap;
    use pnpr_config::HostedConfig;
    use pnpr_policy::PackageRules;
    use pnpr_registry::{
        Ecosystem,
        PackagePattern,
        Registries,
        Registry,
    };

    let mut config = Config::proxy("127.0.0.1:7677".parse().unwrap(), PathBuf::from("unused"));
    config.http.public_url = Some("https://registry.example/base".to_string());
    config.routing.hosted.insert(
        "maven-internal".to_string(),
        HostedConfig::new("maven-internal", PackageRules::default()),
    );
    let mut entries = IndexMap::new();
    entries.insert(
        "maven-internal".to_string(),
        Registry::Hosted {
            patterns: vec![PackagePattern::parse("com.example/*", Ecosystem::Maven).unwrap()],
        },
    );
    entries.insert("maven-upstream".to_string(), Registry::Upstream { patterns: vec![] });
    entries.insert(
        "main".to_string(),
        Registry::Router {
            sources: vec!["maven-internal".to_string(), "maven-upstream".to_string()],
        },
    );
    config.routing.registries = Registries::new(entries, Some("main".to_string()))
        .with_ecosystem("maven-internal".to_string(), Ecosystem::Maven)
        .with_ecosystem("maven-upstream".to_string(), Ecosystem::Maven);
    let context = RouteContext::from_config(&config);

    assert_eq!(
        context
            .local_package(
                "https://registry.example/base/maven/com/example/foo-SNAPSHOT/maven-metadata.xml"
            )
            .as_deref(),
        Some("com.example/foo-SNAPSHOT"),
    );
    assert_eq!(
        context
            .local_package(
                "https://registry.example/base/maven/com/example/my-lib/1.0.0-SNAPSHOT/maven-metadata.xml",
            )
            .as_deref(),
        Some("com.example/my-lib"),
    );
    assert_eq!(
        context
            .local_package(
                "https://registry.example/base/maven/com/lib-SNAPSHOT/maven-metadata.xml"
            )
            .as_deref(),
        Some("com/lib-SNAPSHOT"),
    );

    let mut both_hosted_cfg = config.clone();
    both_hosted_cfg.routing.hosted.insert(
        "maven-public".to_string(),
        HostedConfig::new(
            "maven-public",
            PackageRules::new(vec![], Some(pnpr_policy::AccessList::from_tokens(["$all"]))),
        ),
    );
    both_hosted_cfg.routing.hosted.insert(
        "maven-internal".to_string(),
        HostedConfig::new(
            "maven-internal",
            PackageRules::new(vec![], Some(pnpr_policy::AccessList::from_tokens(["bob"]))),
        ),
    );
    let mut mixed_entries = IndexMap::new();
    mixed_entries.insert(
        "maven-public".to_string(),
        Registry::Hosted {
            patterns: vec![PackagePattern::parse("com/*", Ecosystem::Maven).unwrap()],
        },
    );
    mixed_entries.insert(
        "maven-internal".to_string(),
        Registry::Hosted {
            patterns: vec![PackagePattern::parse("com.example/*", Ecosystem::Maven).unwrap()],
        },
    );
    mixed_entries.insert(
        "main".to_string(),
        Registry::Router {
            sources: vec!["maven-public".to_string(), "maven-internal".to_string()],
        },
    );
    both_hosted_cfg.routing.registries = Registries::new(mixed_entries, Some("main".to_string()))
        .with_ecosystem("maven-public".to_string(), Ecosystem::Maven)
        .with_ecosystem("maven-internal".to_string(), Ecosystem::Maven);
    let ctx = std::sync::Arc::new(RouteContext::from_config(&both_hosted_cfg));
    let secret: std::sync::Arc<[u8]> = std::sync::Arc::from(b"secret".as_slice());
    let anon_footprint = std::sync::Arc::new(std::sync::Mutex::new(crate::Footprint::default()));
    let anon_hook = crate::RouteHook::new(
        std::sync::Arc::clone(&ctx),
        pnpr_policy::Identity::Anonymous,
        std::sync::Arc::clone(&anon_footprint),
        std::sync::Arc::clone(&secret),
    );
    let bob_footprint = std::sync::Arc::new(std::sync::Mutex::new(crate::Footprint::default()));
    let bob_hook = crate::RouteHook::new(
        ctx,
        pnpr_policy::Identity::user("bob"),
        std::sync::Arc::clone(&bob_footprint),
        secret,
    );
    let url = "https://registry.example/base/maven/com/example/foo-SNAPSHOT/maven-metadata.xml";
    let anon_scope = pnpm_network::UpstreamRouteHook::metadata_scope(&anon_hook, url, None);
    let bob_scope = pnpm_network::UpstreamRouteHook::metadata_scope(&bob_hook, url, None);
    assert!(
        matches!(anon_scope, pnpm_network::MetadataCacheScope::Private { .. }),
        "{anon_scope:?}",
    );
    assert!(matches!(bob_scope, pnpm_network::MetadataCacheScope::Private { .. }), "{bob_scope:?}");
    assert_ne!(anon_scope, bob_scope);
    let _ = pnpm_network::UpstreamRouteHook::request_headers(&bob_hook, url, None);
    assert!(
        !bob_footprint
            .lock()
            .unwrap()
            .is_public(),
    );
}

#[test]
fn local_fetch_rejects_urls_that_classification_does_not_recognize() {
    use crate::{
        Footprint,
        RouteHook,
    };
    use pnpm_network::UpstreamRouteHook;
    use pnpr_policy::Identity;
    use std::sync::{
        Arc,
        Mutex,
    };

    let mut config = Config::proxy("127.0.0.1:7677".parse().unwrap(), PathBuf::from("unused"));
    config.http.public_url = Some("https://registry.example/base".to_string());
    let context = RouteContext::from_config(&config);
    assert_eq!(
        context.local_package("https://registry.example:443/base/npm/widget").as_deref(),
        Some("widget"),
    );
    let hook = RouteHook::new(
        Arc::new(context),
        Identity::Anonymous,
        Arc::new(Mutex::new(Footprint::default())),
        Arc::from(b"secret".as_slice()),
    )
    .with_local_fetch(Arc::new(|_, _| panic!("unsafe local dispatch")));
    for url in [
        "https://REGISTRY.example/base/npm/widget",
        "https://registry.example/base/npm/~corp/%2e%2e/~other/widget",
        r"https://registry.example/base/npm\~corp/widget",
        "https://registry.example/base/npm/~co\trp/widget",
    ] {
        assert!(
            hook.fetch_local(url, reqwest::header::HeaderMap::new())
                .is_none(),
            "{url}",
        );
    }
}

#[test]
fn denied_own_origin_package_does_not_share_public_or_authorized_metadata_scope() {
    use crate::{
        Footprint,
        PrivateAccessDescriptor,
        RouteHook,
    };
    use pnpm_network::{
        MetadataCacheScope,
        UpstreamRouteHook,
    };
    use pnpr_policy::{
        AccessList,
        Identity,
        RuleOverride,
    };
    use std::sync::{
        Arc,
        Mutex,
    };

    let mut config = Config::proxy("127.0.0.1:7677".parse().unwrap(), PathBuf::from("unused"));
    config.http.public_url = Some("https://pnpr.example".to_string());
    config.routing.route_policy.public.push(pnpr_config::PublicRoute {
        registry: Some(config.http.public_url().into_owned()),
        package: None,
    });
    let context = Arc::new(RouteContext::from_config(&config));
    let secret: Arc<[u8]> = Arc::from(b"server-secret".as_slice());

    let scope_for = |identity: Identity, url: &str, package: &str| {
        RouteHook::new(
            Arc::clone(&context),
            identity,
            Arc::new(Mutex::new(Footprint::default())),
            Arc::clone(&secret),
        )
        .metadata_scope(url, Some(package))
    };

    assert_eq!(
        scope_for(Identity::Anonymous, "https://pnpr.example/npm/ajv", "ajv"),
        MetadataCacheScope::Public,
    );

    let rules = &config.routing.hosted["local"].rules;
    let table = rules.snapshot();
    let alice_only = table
        .rules()
        .iter()
        .map(|rule| {
            let access = Some(AccessList::from_tokens(["alice"]));
            (rule.pattern.clone(), RuleOverride { access, ..RuleOverride::default() })
        })
        .collect();
    rules.replace(
        table
            .with_overrides(Some(AccessList::from_tokens(["alice"])), alice_only)
            .unwrap(),
    );

    let alice_scope = scope_for(Identity::user("alice"), "https://pnpr.example/npm/ajv", "ajv");
    let bob_scope = scope_for(Identity::user("bob"), "https://pnpr.example/npm/ajv", "ajv");
    let anon_scope = scope_for(Identity::Anonymous, "https://pnpr.example/npm/ajv", "ajv");

    assert_eq!(
        alice_scope,
        MetadataCacheScope::Private {
            descriptor_id: PrivateAccessDescriptor::Hosted { policy_id: "local\0ajv".to_string() }
                .digest_id(&secret),
        },
    );
    assert_ne!(bob_scope, MetadataCacheScope::Public);
    assert_ne!(anon_scope, MetadataCacheScope::Public);
    assert_ne!(bob_scope, alice_scope);
    assert_ne!(anon_scope, alice_scope);

    let upstream_rules = &config.routing.upstreams["npmjs"].rules;
    upstream_rules.replace(
        upstream_rules
            .snapshot()
            .with_overrides(Some(AccessList::from_tokens(["alice"])), Vec::new())
            .unwrap(),
    );
    assert_ne!(
        scope_for(Identity::user("bob"), "https://pnpr.example/npm/~npmjs/lodash", "lodash"),
        MetadataCacheScope::Public,
    );
    assert_ne!(
        scope_for(Identity::user("bob"), "https://pnpr.example/npm/~unknown/lodash", "lodash"),
        MetadataCacheScope::Public,
    );
}

#[test]
fn footprint_serde_roundtrip_and_extend_preserve_descriptors() {
    use crate::{
        Footprint,
        PrivateAccessDescriptor,
    };

    let hosted = PrivateAccessDescriptor::Hosted { policy_id: "local\0@acme/a".to_string() };
    let alias = PrivateAccessDescriptor::Alias {
        alias: "corp".to_string(),
        credential_digest: "deadbeef".to_string(),
        package: Some("@acme/b".to_string()),
    };

    let mut first = Footprint::default();
    first.add(hosted.clone());
    let mut second = Footprint::default();
    second.add(alias.clone());
    first.extend(&second);

    let mut expected = Footprint::default();
    expected.add(hosted);
    expected.add(alias);

    assert_eq!(first, expected);
    let encoded = serde_json::to_string(&first).expect("serialize footprint");
    let decoded: Footprint = serde_json::from_str(&encoded).expect("deserialize footprint");
    assert_eq!(decoded, expected);
    assert_eq!(decoded.digest(b"secret"), expected.digest(b"secret"));
}

#[test]
fn local_index_cache_scopes_follow_registry_grants() {
    use crate::{
        Footprint,
        RouteHook,
    };
    use pnpm_network::{
        MetadataCacheScope,
        UpstreamRouteHook,
    };
    use pnpr_config::HostedConfig;
    use pnpr_policy::{
        AccessList,
        Identity,
        PackageRules,
    };
    use pnpr_registry::{
        Ecosystem,
        Registries,
        Registry,
    };
    use std::sync::{
        Arc,
        Mutex,
    };

    for (ecosystem, entry) in
        [(Ecosystem::Cargo, "index/wi/dg/widget"), (Ecosystem::Pypi, "simple/widget/")]
    {
        let mut config = Config::proxy("127.0.0.1:7677".parse().unwrap(), "unused".into());
        let registry = "internal";
        config.routing.registries = Registries::new(
            std::iter::once((registry.to_string(), Registry::Hosted { patterns: vec![] }))
                .collect(),
            None,
        )
        .with_ecosystem(registry.to_string(), ecosystem)
        .with_defaults(std::iter::once((ecosystem, registry.to_string())).collect());
        config.routing.hosted.insert(
            registry.to_string(),
            HostedConfig::new(
                registry,
                PackageRules::new(vec![], Some(AccessList::from_tokens(["reader"]))),
            ),
        );
        let context = Arc::new(RouteContext::from_config(&config));
        let hook = |identity| {
            RouteHook::new(
                Arc::clone(&context),
                identity,
                Arc::new(Mutex::new(Footprint::default())),
                Arc::from(b"secret".as_slice()),
            )
        };
        let reader = hook(Identity::user("reader"));
        let outsider = hook(Identity::user("outsider"));
        for prefix in ["", "~internal/"] {
            let url = format!(
                "{}/{ecosystem}/{prefix}{entry}",
                config.http.public_url().trim_end_matches('/'),
            );
            let allowed = reader.metadata_scope(&url, None);
            let denied = outsider.metadata_scope(&url, None);
            assert_ne!(allowed, MetadataCacheScope::Public);
            assert_ne!(denied, MetadataCacheScope::Public);
            assert_ne!(allowed, denied);
        }
    }
}
