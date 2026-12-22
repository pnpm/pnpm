use super::{
    super::NpmrcAuth,
    NoEnv,
};
use crate::Config;
use pretty_assertions::assert_eq;
use std::path::Path;

#[test]
fn npm_alias_normalizes_routes_and_credentials() {
    for credential_host in ["registry.npmjs.com", "registry.npmjs.org"] {
        let ini = format!(
            "registry=https://registry.npmjs.com\n@org:registry=https://registry.npmjs.com/\n//{credential_host}/:_authToken=test-token\n",
        );
        let mut config = Config::new();
        NpmrcAuth::from_ini::<NoEnv>(&ini, Path::new("")).apply_to::<NoEnv>(&mut config);
        assert_eq!(config.registry, "https://registry.npmjs.org/");
        assert_eq!(config.registries_by_scope["@org"], "https://registry.npmjs.org/");
        assert_eq!(
            config.auth_headers.for_url("https://registry.npmjs.org/@org%2fpkg"),
            Some("Bearer test-token".to_owned()),
        );
        assert_eq!(config.auth_headers.for_url("https://registry.npmjs.com.evil.example/"), None);
        let original_header =
            (credential_host == "registry.npmjs.com").then(|| "Bearer test-token".to_owned());
        assert_eq!(
            config.auth_headers.for_url("https://registry.npmjs.com/custom/pkg.tgz"),
            original_header,
        );
    }
}

#[test]
fn npm_alias_normalizes_registry_tls_settings() {
    let auth = NpmrcAuth::from_ini::<NoEnv>(
        "//registry.npmjs.com/:cert=client-certificate\n//registry.npmjs.com/:key=client-key\n",
        Path::new(""),
    );
    let tls = &auth.tls.by_uri["//registry.npmjs.org/"];
    assert_eq!(tls.cert.as_deref(), Some("client-certificate"));
    assert_eq!(tls.key.as_deref(), Some("client-key"));
    assert_eq!(auth.tls.by_uri["//registry.npmjs.com/"], *tls);
}
