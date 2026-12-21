use super::upstream_fetch_guard;
use pnpr_config::{
    Config,
    PublicRoute,
    UpstreamConfig,
};
use pnpr_fixtures::MockConfigPresets;
use pnpr_route::RouteContext;
use reqwest::header::HeaderMap;
use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc,
        RwLock,
    },
};
use url::Url;

#[test]
fn official_upstreams_allow_only_their_own_download_host() {
    let mut config =
        Config::proxy(SocketAddr::from(([127, 0, 0, 1], 4873)), PathBuf::from("unused"));
    config.routing.route_policy.public.push(PublicRoute {
        registry: Some("https://approved.test/files/".to_string()),
        package: None,
    });
    let guard_context = Arc::new(RwLock::new(Arc::new(RouteContext::from_config(&config))));
    for (base, allowed, denied) in [
        (
            "https://index.crates.io/",
            "https://static.crates.io/crates/demo/demo-1.0.0.crate",
            "https://files.pythonhosted.org/wheel.whl",
        ),
        (
            "https://pypi.org/simple",
            "https://files.pythonhosted.org/wheel.whl",
            "https://static.crates.io/crates/demo/demo-1.0.0.crate",
        ),
        (
            "https://github.com/oven-sh/bun/releases/download/",
            "https://release-assets.githubusercontent.com/github-production-release-asset/1",
            "https://files.pythonhosted.org/wheel.whl",
        ),
        (
            "https://api.github.com",
            "https://github.com/acme/tool/releases/download/v1.0.0/tool.tar.gz",
            "https://raw.githubusercontent.com/acme/tool/main/tool",
        ),
    ] {
        let upstream = UpstreamConfig::with_defaults(base.to_string(), HeaderMap::new());
        let guard = upstream_fetch_guard(&guard_context, &upstream);
        assert!(guard(&Url::parse(allowed).unwrap()));
        assert!(guard(&Url::parse("https://approved.test/files/archive").unwrap()));
        for rejected in [
            denied,
            "http://169.254.169.254/metadata",
            "http://127.0.0.1/private",
            "https://attacker.test/archive",
            "https://approved.test/private",
            "https://token@approved.test/files/archive",
        ] {
            assert!(!guard(&Url::parse(rejected).unwrap()), "{rejected}");
        }
    }
}
