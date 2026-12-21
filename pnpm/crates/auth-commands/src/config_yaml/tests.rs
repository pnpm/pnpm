use super::{
    ConfigYamlFields,
    Value,
    login_fields,
    logout_fields,
};
use pretty_assertions::assert_eq;
use serde_json::json;

/// The value `login_fields` assigns to `key`, or `None` when the login does
/// not touch that field.
fn field(fields: &ConfigYamlFields, key: &str) -> Option<Value> {
    fields
        .iter()
        .find(|(name, _)| *name == key)
        .map(|(_, value)| value.clone())
}

fn login(document: Option<&str>, scope: Option<&str>) -> ConfigYamlFields {
    login_fields(document, "https://registry.example/", scope).expect("the document parses")
}

#[test]
fn a_scoped_login_records_its_route() {
    let fields = login(None, Some("@acme"));

    assert_eq!(field(&fields, "_auth"), None);
    assert_eq!(
        field(&fields, "registries"),
        Some(json!({ "https://registry.example/": { "scopes": ["@acme"] } })),
    );
}

/// Declaring the registry's `scopes` would claim it as the default for
/// resolution.
#[test]
fn an_unscoped_login_records_no_route() {
    assert_eq!(login(None, None), vec![]);
}

/// `_auth` outranks `auth.ini`, so a credential the new token replaces must
/// not stay behind to shadow it. Other grants stay, the same scope's token at
/// another registry among them.
#[test]
fn a_scoped_login_drops_the_scope_s_old_token_and_keeps_the_rest() {
    let document = "\
_auth:
  https://other.example/:
    '@': { authToken: other-token }
    '@acme': { authToken: other-scope-token }
  https://registry.example/:
    '@': { authToken: own-token }
    '@acme': { authToken: stale-token }
    '@kept': { authToken: kept-token }
";

    assert_eq!(
        field(&login(Some(document), Some("@acme")), "_auth"),
        Some(json!({
            "https://other.example/": {
                "@": { "authToken": "other-token" },
                "@acme": { "authToken": "other-scope-token" },
            },
            "https://registry.example/": {
                "@": { "authToken": "own-token" },
                "@kept": { "authToken": "kept-token" },
            },
        })),
    );
}

/// The bare `@` is each registry's own credential rather than a scope, so an
/// unscoped login to one registry must not forget another's.
#[test]
fn an_unscoped_login_drops_only_its_registry_s_own_token() {
    let document = "\
_auth:
  https://other.example/:
    '@': { authToken: other-token }
  https://registry.example/:
    '@': { authToken: stale-token }
    '@acme': { authToken: scoped-token }
";

    assert_eq!(
        field(&login(Some(document), None), "_auth"),
        Some(json!({
            "https://other.example/": { "@": { "authToken": "other-token" } },
            "https://registry.example/": { "@acme": { "authToken": "scoped-token" } },
        })),
    );
}

/// A registry left holding nothing goes with its last credential, rather than
/// staying as an empty entry.
#[test]
fn a_login_that_empties_the_setting_deletes_it() {
    let document = "\
_auth:
  https://registry.example/:
    '@acme': { authToken: old-token }
";

    assert_eq!(field(&login(Some(document), Some("@acme")), "_auth"), Some(Value::Null));
}

/// The reader matches a credential to a host by the normalized URL, so every
/// spelling of the registry names the credential the login replaces.
#[test]
fn a_login_drops_every_spelling_of_its_registry() {
    let document = "\
_auth:
  https://registry.example:
    '@': { authToken: shadowed-token }
  HTTPS://Registry.Example:443/:
    '@': { authToken: winning-token }
  https://other.example/:
    '@': { authToken: other-token }
";

    assert_eq!(
        field(&login(Some(document), None), "_auth"),
        Some(json!({ "https://other.example/": { "@": { "authToken": "other-token" } } })),
    );
}

/// The reader matches a credential by its scheme-less key, so a token stored
/// under the other scheme is the one the new login replaces.
#[test]
fn a_scoped_login_drops_the_scope_s_token_under_another_scheme() {
    let document = "\
_auth:
  http://registry.example/:
    '@acme': { authToken: stale-token }
    '@kept': { authToken: kept-token }
";

    assert_eq!(
        field(&login(Some(document), Some("@acme")), "_auth"),
        Some(json!({ "http://registry.example/": { "@kept": { "authToken": "kept-token" } } })),
    );
}

/// The npm registry's `.com` alias authenticates the canonical host too, so a
/// login there replaces the token stored under the alias.
#[test]
fn a_login_to_the_npm_registry_drops_the_token_under_its_alias() {
    let document = "\
_auth:
  https://registry.npmjs.com/:
    '@': { authToken: stale-token }
";

    let fields = login_fields(Some(document), "https://registry.npmjs.org/", None)
        .expect("the document parses");

    assert_eq!(field(&fields, "_auth"), Some(Value::Null));
}

#[test]
fn a_scoped_login_to_the_npm_registry_drops_the_token_under_its_http_alias() {
    let document = "\
_auth:
  http://registry.npmjs.com/:
    '@acme': { authToken: stale-token }
  https://other.example/:
    '@acme': { authToken: other-token }
";

    let fields = login_fields(Some(document), "https://registry.npmjs.org/", Some("@acme"))
        .expect("the document parses");

    assert_eq!(
        field(&fields, "_auth"),
        Some(json!({ "https://other.example/": { "@acme": { "authToken": "other-token" } } })),
    );
}

#[test]
fn a_route_joins_the_registry_s_existing_declaration() {
    let document = "\
registries:
  https://registry.example/:
    serverType: pnpr
    scopes: ['@already']
";

    assert_eq!(
        field(&login(Some(document), Some("@acme")), "registries"),
        Some(json!({
            "https://registry.example/": {
                "serverType": "pnpr",
                "scopes": ["@already", "@acme"],
            },
        })),
    );
}

#[test]
fn a_route_that_is_already_declared_is_not_repeated() {
    let document = "\
registries:
  https://registry.example/:
    scopes: ['@acme']
";

    assert_eq!(
        field(&login(Some(document), Some("@acme")), "registries"),
        Some(json!({ "https://registry.example/": { "scopes": ["@acme"] } })),
    );
}

/// The reader refuses a `registries` map that mixes declarations with
/// `<scope>: <url>` entries, so a document written in the older shape is
/// extended in it.
#[test]
fn a_route_follows_the_scope_keyed_shape_the_document_already_uses() {
    let document = "\
registries:
  '@existing': https://other.example/
";

    assert_eq!(
        field(&login(Some(document), Some("@acme")), "registries"),
        Some(json!({
            "@existing": "https://other.example/",
            "@acme": "https://registry.example/",
        })),
    );
}

/// A `pnpm logout` revokes the registry's own token and nothing else, so the
/// grants it did not end must survive it.
#[test]
fn a_logout_drops_the_registry_s_own_token_and_keeps_its_scoped_ones() {
    let document = "\
_auth:
  https://registry.example/:
    '@': { authToken: default-token }
    '@acme': { authToken: scoped-token }
  https://other.example/:
    '@': { authToken: other-token }
";

    assert_eq!(
        logout_fields(Some(document), "https://registry.example/").expect("the document parses"),
        vec![(
            "_auth",
            json!({
                "https://registry.example/": { "@acme": { "authToken": "scoped-token" } },
                "https://other.example/": { "@": { "authToken": "other-token" } },
            }),
        )],
    );
}

/// Logging out of a registry whose only credential is a scoped one revokes
/// nothing of its own, so there is nothing to take away.
#[test]
fn a_logout_of_a_registry_holding_only_scoped_tokens_writes_nothing() {
    let document = "\
_auth:
  https://registry.example/:
    '@acme': { authToken: scoped-token }
";

    assert!(
        logout_fields(Some(document), "https://registry.example/")
            .expect("the document parses")
            .is_empty(),
    );
}

#[test]
fn a_logout_of_the_last_registry_deletes_the_setting() {
    let document = "\
_auth:
  https://registry.example/:
    '@': { authToken: only-token }
";

    assert_eq!(
        logout_fields(Some(document), "https://registry.example/").expect("the document parses"),
        vec![("_auth", Value::Null)],
    );
}

#[test]
fn a_logout_of_a_registry_with_no_credential_writes_nothing() {
    let document = "\
_auth:
  https://other.example/:
    '@': { authToken: other-token }
";

    assert!(
        logout_fields(Some(document), "https://registry.example/")
            .expect("the document parses")
            .is_empty(),
    );
    assert!(logout_fields(None, "https://registry.example/").expect("no document").is_empty());
}

/// The route outlives the credential: which registry a scope resolves from
/// is a preference the user may still want.
#[test]
fn a_logout_leaves_the_route_in_place() {
    let document = "\
_auth:
  https://registry.example/:
    '@acme': { authToken: scoped-token }
registries:
  https://registry.example/:
    scopes: ['@acme']
";

    let fields =
        logout_fields(Some(document), "https://registry.example/").expect("the document parses");

    assert_eq!(field(&fields, "registries"), None);
}

#[test]
fn a_document_that_is_not_yaml_is_an_error() {
    let error = login_fields(Some("_auth: [unclosed\n"), "https://registry.example/", None);

    assert!(error.is_err(), "a malformed document must not be silently replaced");
}

/// The reader refuses a `registries` that routes one scope to two registries,
/// so a login that moves a scope has to take it off the registry it left.
#[test]
fn a_route_moves_off_the_registry_it_used_to_point_at() {
    let document = "\
registries:
  https://old.example/:
    serverType: pnpr
    scopes: ['@acme', '@kept']
  https://bare.example/:
    scopes: ['@acme']
";

    assert_eq!(
        field(&login(Some(document), Some("@acme")), "registries"),
        Some(json!({
            "https://old.example/": { "serverType": "pnpr", "scopes": ["@kept"] },
            "https://registry.example/": { "scopes": ["@acme"] },
        })),
    );
}

/// A logout must find a differently spelled entry, or it would revoke a token on the registry and
/// leave a usable copy of it in the file.
#[test]
fn a_logout_finds_a_differently_spelled_entry_for_its_registry() {
    let document = "\
_auth:
  https://registry.example:
    '@': { authToken: only-token }
";

    assert_eq!(
        logout_fields(Some(document), "https://registry.example/").expect("the document parses"),
        vec![("_auth", Value::Null)],
    );
}

fn rollback(current: Option<&str>, prior: Option<&str>, key: &str, scope: Option<&str>) -> Value {
    super::rollback_field(current, prior, key, "https://registry.example/", scope)
        .expect("the documents parse")
}

#[test]
fn a_rollback_restores_a_credential_under_its_original_registry_url() {
    let prior = "\
_auth:
  https://registry.example:
    '@acme': { authToken: prior-token }
";

    assert_eq!(
        rollback(Some("cache-dir: /cache\n"), Some(prior), "_auth", Some("@acme")),
        json!({
            "https://registry.example": {
                "@acme": { "authToken": "prior-token" },
            },
        }),
    );
}

#[test]
fn a_route_a_concurrent_login_added_survives_the_rollback() {
    let prior = "registries:\n  \"@acme\": https://registry.example/\n";
    // This login's write plus the route a concurrent login has since saved
    // for its own scope.
    let current = "registries:\n  \"@acme\": https://registry.example/\n  \"@other\": https://registry.other/\n";

    assert_eq!(
        rollback(Some(current), Some(prior), "registries", Some("@acme")),
        json!({
            "@acme": "https://registry.example/",
            "@other": "https://registry.other/",
        }),
    );
}

#[test]
fn rolling_a_login_written_route_back_keeps_a_concurrent_scopes_route() {
    // No route in the snapshot, so the login wrote one and the rollback takes
    // it away; the concurrent login's route stays.
    let prior = "cache-dir: /cache\n";
    let current = "cache-dir: /cache\nregistries:\n  \"@acme\": https://registry.example/\n  \"@other\": https://registry.other/\n";

    assert_eq!(
        rollback(Some(current), Some(prior), "registries", Some("@acme")),
        json!({ "@other": "https://registry.other/" }),
    );
}

#[test]
fn a_reroute_rolls_back_to_the_snapshot_registry_keeping_a_concurrent_scopes_route() {
    // The snapshot routed `@acme` at both registries; the login rerouted it
    // to `registry.example` alone, and a concurrent login has since routed
    // `@other` at `registry.other`.
    let prior = "registries:\n  https://registry.other/:\n    scopes:\n      - \"@acme\"\n  https://registry.example/:\n    scopes:\n      - \"@acme\"\n";
    let current = "registries:\n  https://registry.other/:\n    scopes:\n      - \"@other\"\n  https://registry.example/:\n    scopes:\n      - \"@acme\"\n";

    assert_eq!(
        rollback(Some(current), Some(prior), "registries", Some("@acme")),
        json!({
            "https://registry.other/": { "scopes": ["@other", "@acme"] },
            "https://registry.example/": { "scopes": ["@acme"] },
        }),
    );
}

#[test]
fn a_reroute_restores_a_snapshot_declaration_removed_by_the_login() {
    let prior = "\
registries:
  https://old.example/:
    serverType: pnpr
    scopes: ['@acme', '@other']
";
    let current = "\
registries:
  https://registry.example/:
    scopes: ['@acme']
  https://other.example/:
    scopes: ['@other']
";

    assert_eq!(
        rollback(Some(current), Some(prior), "registries", Some("@acme")),
        json!({
            "https://old.example/": {
                "serverType": "pnpr",
                "scopes": ["@acme"],
            },
            "https://other.example/": {
                "scopes": ["@other"],
            },
        }),
    );
}

#[test]
fn a_concurrent_reroute_of_the_scope_survives_the_rollback() {
    // The snapshot routed `@acme` at `registry.other`; this login rerouted
    // it to `registry.example`, and a concurrent login has rerouted it to
    // `registry.third` since.
    let prior = "registries:\n  \"@acme\": https://registry.other/\n";
    let current = "registries:\n  \"@acme\": https://registry.third/\n";

    assert_eq!(
        rollback(Some(current), Some(prior), "registries", Some("@acme")),
        json!({ "@acme": "https://registry.third/" }),
    );
}

#[test]
fn a_concurrent_reroute_of_a_scoped_declaration_survives_the_rollback() {
    // The snapshot routed `@acme` at both registries; this login rerouted it
    // to `registry.example` alone, and a concurrent login has rerouted it to
    // `registry.third` since.
    let prior = "registries:\n  https://registry.other/:\n    scopes:\n      - \"@acme\"\n  https://registry.example/:\n    scopes:\n      - \"@acme\"\n";
    let current = "registries:\n  https://registry.third/:\n    scopes:\n      - \"@acme\"\n";

    assert_eq!(
        rollback(Some(current), Some(prior), "registries", Some("@acme")),
        json!({ "https://registry.third/": { "scopes": ["@acme"] } }),
    );
}
