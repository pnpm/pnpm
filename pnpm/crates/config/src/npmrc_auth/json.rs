use super::{
    BTreeMap,
    BTreeSet,
    Config,
    DEFAULT_REGISTRY_SCOPE,
    EnvVar,
    IndexMap,
    NpmrcAuth,
    env_replace_lossy,
    is_package_scope,
    nerf_dart,
    split_creds_key,
};
use pnpm_network::{
    canonicalize_npm_registry_url,
    normalize_registry_url,
};
use std::borrow::Cow;

/// What the config files (the `.npmrc` files as much as the yamls)
/// declared about registry routing, as opposed to what the cascade merely
/// resolved to. Collected before each layer is applied, because applying it
/// is what makes the two indistinguishable by value.
#[derive(Debug, Default, Clone)]
pub struct DeclaredRegistries {
    /// Whether any config file named the registry packages resolve from,
    /// through `registry` or a `registries` entry routing the bare `@`.
    pub registry: bool,
    /// The package scopes any config file routed.
    pub scopes: BTreeSet<String>,
}

impl DeclaredRegistries {
    /// Whether a config file already declared the route for `scope`, whose
    /// `"default"` spelling names the default registry.
    fn covers(&self, scope: &str) -> bool {
        if scope == "default" {
            return self.registry;
        }
        self.scopes.contains(scope)
    }
}

/// Which of `_auth`'s two trusted sources a value came from. They differ in
/// standing, not in shape: the environment is the operator's channel and
/// mandates its routes, while the config file is the user's own store and
/// only fills in what nothing else declares.
#[derive(Clone, Copy)]
enum JsonAuthOrigin {
    Env,
    File,
}

/// The parsed `_auth` setting: registry URL → scope → credentials.
/// See [`NpmrcAuth::from_json_sources`].
///
/// [`IndexMap`] preserves source order so a later entry wins for a
/// duplicate inferred route (`"@"` / `@scope` across different hosts),
/// a `BTreeMap` would re-sort and could pick a different host.
#[derive(Debug, serde::Deserialize)]
struct JsonAuth(IndexMap<JsonAuthRegistry, JsonAuthEntries>);

/// The entries under one registry URL. A key that starts with `@` is a scope
/// and is held to its full shape, and so is one shaped like a scope entry:
/// a mistyped scope would otherwise drop its route, and its packages would
/// resolve from another registry. Any other key is a field a later pnpm may
/// define, and is skipped with a warning: the global config is shared by
/// every pnpm version on the machine, and one an older version does not know
/// must not stop it.
#[derive(Debug)]
struct JsonAuthEntries {
    scopes: IndexMap<JsonAuthScope, JsonAuthCreds>,
    unknown_fields: Vec<String>,
}

impl<'de> serde::Deserialize<'de> for JsonAuthEntries {
    fn deserialize<De: serde::Deserializer<'de>>(deserializer: De) -> Result<Self, De::Error> {
        use serde::de::Error as _;
        let raw = IndexMap::<String, serde_json::Value>::deserialize(deserializer)?;
        let mut entries = JsonAuthEntries { scopes: IndexMap::new(), unknown_fields: Vec::new() };
        for (key, value) in raw {
            if !key.starts_with('@') {
                if value.get("authToken").is_some() {
                    return Err(De::Error::custom(format!(
                        r#"scope "{key}" must be "@" or a package scope like "@org" (did you mean "@{key}"?)"#,
                    )));
                }
                entries.unknown_fields.push(key);
                continue;
            }
            let scope = JsonAuthScope::try_from(key).map_err(De::Error::custom)?;
            let creds = serde_json::from_value(value).map_err(De::Error::custom)?;
            entries.scopes.insert(scope, creds);
        }
        Ok(entries)
    }
}

/// A registry URL `_auth` key. Validated to be an HTTP or HTTPS URL with no
/// userinfo, query, or fragment (those can carry secrets), then stored
/// normalized (trailing slash) and nerf-darted for the credential key.
/// Parsed with the `url` crate.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Deserialize)]
#[serde(try_from = "String")]
struct JsonAuthRegistry {
    normalized: String,
    nerfed: String,
}

/// Validate a registry URL as an `_auth` key, returning it normalized.
///
/// The single home of the rule, so a writer of the setting (`pnpm login`
/// recording what it was granted) refuses up front exactly what the reader
/// would refuse afterwards, rather than leaving a document that no later
/// command can load.
///
/// Error messages never echo the URL: it can embed secrets in userinfo or a
/// query string, and they reach logs.
pub fn validate_json_auth_registry(value: &str) -> Result<String, String> {
    let Ok(url) = url::Url::parse(value) else {
        return Err("an `_auth` key is not a valid http(s) registry URL".to_string());
    };
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err("an `_auth` registry URL must use http or https".to_string());
    }
    let Some(host) = url.host_str() else {
        return Err("an `_auth` registry URL must have a host".to_string());
    };
    // A credential-free label for the remaining messages.
    let label = match url.port() {
        Some(port) => format!("{}://{host}:{port}", url.scheme()),
        None => format!("{}://{host}", url.scheme()),
    };
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(format!(
            "registry URL {label} must not include credentials, a query, or a fragment",
        ));
    }
    let normalized = normalize_registry_url(url.as_str());
    if nerf_dart(&normalized).is_empty() {
        return Err(format!("registry URL {label} is not a valid registry URL"));
    }
    Ok(normalized.into_owned())
}

/// Whether `scope` is a key `_auth` accepts: the bare `@` standing for the
/// registry itself, or a package scope such as `@org`. Shares its home with
/// [`validate_json_auth_registry`] for the same reason.
#[must_use]
pub fn is_json_auth_scope(scope: &str) -> bool {
    scope == DEFAULT_REGISTRY_SCOPE || is_package_scope(scope)
}

impl TryFrom<String> for JsonAuthRegistry {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let normalized = validate_json_auth_registry(&value)?;
        let nerfed = if canonicalize_npm_registry_url(&value) == value {
            nerf_dart(&normalized)
        } else {
            nerf_dart(&value)
        };
        Ok(JsonAuthRegistry { normalized, nerfed })
    }
}

/// A scope key within a registry: `@` for registry-wide/default credentials,
/// or a package scope like `@org`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Deserialize)]
#[serde(try_from = "String")]
enum JsonAuthScope {
    Default,
    Package(String),
}

impl TryFrom<String> for JsonAuthScope {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value == DEFAULT_REGISTRY_SCOPE {
            return Ok(JsonAuthScope::Default);
        }
        if is_package_scope(&value) {
            return Ok(JsonAuthScope::Package(value));
        }
        Err(format!(r#"scope "{value}" must be "@" or a package scope like "@org""#))
    }
}

/// Credentials for one registry scope. Only `authToken` is accepted; the
/// deprecated `basicAuth` / `username` + `password` forms are rejected via
/// `deny_unknown_fields`.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct JsonAuthCreds {
    #[serde(rename = "authToken")]
    auth_token: String,
}

impl NpmrcAuth {
    /// Parse the structured `_auth` setting from its two trusted, non-repo
    /// sources (the global pnpm `config.yaml` (`global_value`) and the
    /// `pnpm_config__auth` env var) global-first then env, so the env var
    /// wins on conflict.
    ///
    /// Parsing is strict: a malformed value (bad JSON, wrong shape, invalid
    /// registry URL or scope, an unsupported credential field) is a hard
    /// error, not a warning; both sources are user-controlled, so a typo
    /// should surface immediately rather than silently drop auth.
    ///
    /// The env var exists because GitHub Actions / bash / zsh drop env var
    /// names containing `/`, `:`, or `.`, breaking the
    /// `pnpm_config_//host/:_authToken=…` form on CI (pnpm/pnpm#12314).
    /// Only credential values expand environment placeholders; registry and
    /// scope keys keep their validated routing semantics.
    pub fn from_json_sources<Sys: EnvVar>(
        global_value: Option<&serde_json::Value>,
    ) -> Result<Self, serde_json::Error> {
        let mut auth = NpmrcAuth::default();
        if let Some(global_value) = global_value {
            auth.apply_json_auth(
                serde_json::from_value(global_value.clone())?,
                JsonAuthOrigin::File,
            );
        }
        // Lowercase is the documented form; UPPER covers the all-caps shell
        // convention some CI runners apply.
        let env_value = Sys::var("pnpm_config__auth")
            .filter(|value| !value.is_empty())
            .or_else(|| Sys::var("PNPM_CONFIG__AUTH").filter(|value| !value.is_empty()));
        if let Some(value) = env_value {
            auth.apply_json_auth(serde_json::from_str(&value)?, JsonAuthOrigin::Env);
        }
        auth.expand_json_auth_tokens::<Sys>();
        Ok(auth)
    }

    fn expand_json_auth_tokens<Sys: EnvVar>(&mut self) {
        for creds in self.creds_by_scope_by_uri.values_mut().flat_map(|scopes| scopes.values_mut())
        {
            let Some(token) = creds.auth_token.as_mut() else {
                continue;
            };
            let (expanded, unresolved) = env_replace_lossy::<Sys>(token);
            *token = expanded;
            self.warnings.extend(
                unresolved
                    .into_iter()
                    .map(|placeholder| {
                        format!("Failed to replace env in config: {placeholder} in _auth.authToken")
                    }),
            );
        }
    }

    /// Fold a parsed [`JsonAuth`] into `self` (last-write-wins, so the env
    /// object applied after the global one overrides on conflict): each
    /// entry becomes a `//host/:_authToken` credential and an inferred
    /// registry route (see [`crate::npmrc_auth::NpmrcRoutes::json_env`]).
    fn apply_json_auth(&mut self, parsed: JsonAuth, origin: JsonAuthOrigin) {
        for (registry, entries) in parsed.0 {
            self.warnings.extend(
                entries.unknown_fields
                    .iter()
                    .map(|field| {
                        format!(
                            "Ignoring the unknown field {field:?} under {} in _auth",
                            registry.normalized,
                        )
                    }),
            );
            for (scope, creds) in entries.scopes {
                self.apply_json_entry(&registry, scope, &creds.auth_token, origin);
            }
        }
    }

    /// One `registry → scope → token` entry of a parsed [`JsonAuth`].
    fn apply_json_entry(
        &mut self,
        registry: &JsonAuthRegistry,
        scope: JsonAuthScope,
        auth_token: &str,
        origin: JsonAuthOrigin,
    ) {
        let is_default = matches!(scope, JsonAuthScope::Default);
        let key = match &scope {
            JsonAuthScope::Default => format!("{}:_authToken", registry.nerfed),
            JsonAuthScope::Package(scope) => format!("{}:{scope}:_authToken", registry.nerfed),
        };
        if let Some((uri, suffix)) = split_creds_key(&key) {
            self.apply_uri_creds_field(uri, suffix, auth_token);
        }
        let route_key = match scope {
            JsonAuthScope::Default => "default".to_string(),
            JsonAuthScope::Package(scope) => scope,
        };
        match origin {
            JsonAuthOrigin::Env => {
                if is_default {
                    self.routes.json_env_default_candidates.push(registry.normalized.clone());
                }
                self.routes.json_env.insert(route_key, registry.normalized.clone());
            }
            JsonAuthOrigin::File => {
                self.routes.json_file.insert(route_key, registry.normalized.clone());
            }
        }
    }

    /// Apply the [`crate::npmrc_auth::NpmrcRoutes::json_env`] routes. Unlike
    /// [`Self::apply_registry_and_warn`] (which runs *before* workspace
    /// yaml), this is called *after* yaml so the inferred routes win over
    /// repo-controlled registries.
    ///
    /// The file-sourced routes fill in only what a config file has not
    /// declared, which `declared` names: provenance rather than value,
    /// because pinning the registry a lower layer already resolved to is
    /// still a declaration, while the builtin default is not one. The
    /// environment-sourced routes replace whatever they find.
    pub fn apply_json_env_registries(
        &mut self,
        config: &mut Config,
        declared: &DeclaredRegistries,
    ) {
        let _ = self.apply_json_env_registries_tracking(config, declared);
    }

    pub(crate) fn apply_json_env_registries_tracking(
        &mut self,
        config: &mut Config,
        declared: &DeclaredRegistries,
    ) -> InferredFileRoutes {
        let scoped_urls = declared_scope_registry_urls(config, &self.routes.json_env);
        let prior_default = config.registry.clone();
        let mut routes = self.apply_file_routes(config, declared, &scoped_urls);
        let default_overridden_by_env =
            self.apply_env_routes(config, declared, &scoped_urls, &mut routes);
        InferredFileRoutes { prior_default, default_overridden_by_env, routes }
    }

    fn apply_file_routes(
        &mut self,
        config: &mut Config,
        declared: &DeclaredRegistries,
        scoped_urls: &BTreeSet<String>,
    ) -> BTreeMap<String, String> {
        let mut applied = BTreeMap::new();
        let file_routes = std::mem::take(&mut self.routes.json_file);
        for (scope, url) in file_routes
            .into_iter()
            .filter(|(scope, _)| !declared.covers(scope))
        {
            if scope == "default" {
                if !scoped_urls.contains(normalize_registry_url(&url).as_ref()) {
                    config.registry.clone_from(&url);
                    applied.insert(scope, url);
                }
            } else {
                config.registries_by_scope.insert(scope.clone(), url.clone());
                applied.insert(scope, url);
            }
        }
        applied
    }

    fn apply_env_routes(
        &mut self,
        config: &mut Config,
        declared: &DeclaredRegistries,
        scoped_urls: &BTreeSet<String>,
        inferred_file_routes: &mut BTreeMap<String, String>,
    ) -> bool {
        for (scope, url) in std::mem::take(&mut self.routes.json_env) {
            if scope != "default" {
                inferred_file_routes.remove(&scope);
                config.registries_by_scope.insert(scope, url);
            }
        }

        let candidates: Vec<String> = std::mem::take(&mut self.routes.json_env_default_candidates)
            .into_iter()
            .filter(|url| !scoped_urls.contains(normalize_registry_url(url).as_ref()))
            .collect();

        if let Some(url) =
            select_default_candidate(&candidates, &config.registry, declared.registry)
        {
            inferred_file_routes.remove("default");
            config.registry.clone_from(&url);
            config.registries_by_scope.insert("default".to_string(), url);
            return true;
        }
        false
    }
}

/// Routes inferred from `_auth` in the global `config.yaml`.
///
/// Kept until env and CLI layers finish so warnings fire only for routes
/// that remain in effect.
#[derive(Debug, Default)]
pub(crate) struct InferredFileRoutes {
    prior_default: String,
    default_overridden_by_env: bool,
    routes: BTreeMap<String, String>,
}

impl InferredFileRoutes {
    /// Emit a deprecation warning for each inferred `_auth` route that stays
    /// in effect after env and CLI overrides and changes the resolved registry.
    pub(crate) fn warn_effective(self, config: &mut Config, declared: &DeclaredRegistries) {
        if self.routes.is_empty() {
            return;
        }
        let baseline_normalized =
            normalize_registry_url(self.baseline_default(config, declared)).into_owned();
        for (url, mut scopes) in self.effective_scopes_by_url(&baseline_normalized, declared) {
            let message = format_inferred_route_warning(&url, &mut scopes);
            tracing::warn!(target: "pacquet::npmrc", "{message}");
            config.npmrc_warnings.push(message);
        }
    }

    fn baseline_default<'a>(
        &'a self,
        config: &'a Config,
        declared: &DeclaredRegistries,
    ) -> &'a str {
        if self.default_overridden_by_env || declared.registry {
            config.registry.as_str()
        } else {
            self.prior_default.as_str()
        }
    }

    fn effective_scopes_by_url(
        self,
        baseline_normalized: &str,
        declared: &DeclaredRegistries,
    ) -> BTreeMap<String, Vec<String>> {
        let mut scopes_by_url: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (scope, url) in self.routes {
            if declared.covers(&scope)
                || normalize_registry_url(&url)
                    == baseline_route_for_scope(&scope, baseline_normalized)
            {
                continue;
            }
            let scope_label =
                if scope == "default" { DEFAULT_REGISTRY_SCOPE.to_string() } else { scope };
            scopes_by_url
                .entry(url)
                .or_default()
                .push(scope_label);
        }
        scopes_by_url
    }
}

fn baseline_route_for_scope<'a>(scope: &str, baseline_default: &'a str) -> Cow<'a, str> {
    if scope == "@jsr" {
        normalize_registry_url(crate::DEFAULT_JSR_REGISTRY)
    } else {
        Cow::Borrowed(baseline_default)
    }
}

fn format_inferred_route_warning(url: &str, scopes: &mut [String]) -> String {
    scopes.sort();
    let scopes_list = scopes
        .iter()
        .map(|scope| format!(r#""{scope}""#))
        .collect::<Vec<_>>()
        .join(", ");
    let entry = format!(r#"registries: {{ "{url}": {{ scopes: [{scopes_list}] }} }}"#);
    format!(
        "Inferring registry routes from _auth in the global config.yaml is deprecated \
         and will be removed in a future major release. Add a registries entry to keep \
         routing to {url}: {entry}",
    )
}

/// The URLs of the scope registries a config file declared and the `_auth`
/// env var does not re-route. An `@` credential in `_auth` for one of them
/// authenticates that registry; it does not make it the default.
fn declared_scope_registry_urls(
    config: &Config,
    json_env: &std::collections::BTreeMap<String, String>,
) -> BTreeSet<String> {
    config.registries_by_scope
        .iter()
        .filter(|(scope, _)| scope.as_str() != "default" && !json_env.contains_key(*scope))
        .map(|(_, url)| normalize_registry_url(url).into_owned())
        .collect()
}

fn select_default_candidate(
    candidates: &[String],
    current_default: &str,
    has_declared_registry: bool,
) -> Option<String> {
    if candidates.is_empty() {
        return None;
    }
    if has_declared_registry && candidates.len() > 1 {
        let current_normalized = normalize_registry_url(current_default);
        candidates
            .iter()
            .find(|url| normalize_registry_url(url) == current_normalized)
            .cloned()
    } else {
        candidates.last().cloned()
    }
}
