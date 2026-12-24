//! What the registry answers for the dependencies an `audit --fix update`
//! could re-resolve.

use crate::{
    cli_args::{
        catalogs::configured_catalogs,
        outdated::query::trust_gate,
    },
    state::State,
};
use futures_util::{
    StreamExt,
    stream,
};
use node_semver::Version;
use pnpm_config_parse_overrides::parse_overrides_iter;
use pnpm_lockfile::Lockfile;
use pnpm_package_manager::{
    PickPolicy,
    ResolutionObserver,
    VersionsOverrider,
    create_configured_registry_resolver,
};
use pnpm_resolving_default_resolver::DefaultResolver;
use pnpm_resolving_resolver_base::{
    ResolutionPolicyOptions,
    ResolveOptions,
    WantedDependency,
};
use serde_json::Value;
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    sync::Arc,
};

/// How many registry lookups run at once.
const CONCURRENT_LOOKUPS: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Request {
    /// The version the lockfile holds, which no resolution policy applies to.
    Locked { name: String, specifier: String },
    /// The version an update picks for a declared dependency.
    Declared { alias: String, specifier: String },
}

pub(super) struct Pick {
    pub(super) name: String,
    pub(super) version: Version,
    manifest: Arc<Value>,
}

impl Pick {
    /// The `(alias, specifier)` pairs the package installs. An entry of
    /// `optionalDependencies` replaces the same one of `dependencies`.
    pub(super) fn dependencies(&self) -> HashMap<&str, &str> {
        ["dependencies", "optionalDependencies"]
            .into_iter()
            .filter_map(|field| self.manifest.get(field)?.as_object())
            .flatten()
            .filter_map(|(alias, specifier)| Some((alias.as_str(), specifier.as_str()?)))
            .collect()
    }
}

/// The picks the update would make, under its own version guard and release
/// age exclusions, and with the lockfile's overrides applied to what each
/// picked package declares.
pub(super) struct RegistryPicks {
    resolver: DefaultResolver,
    update_options: ResolveOptions,
    overrider: Option<VersionsOverrider>,
    picks: HashMap<Request, Option<Pick>>,
}

impl RegistryPicks {
    pub(super) fn new(
        state: &State,
        lockfile: &Lockfile,
        observer: &dyn ResolutionObserver,
    ) -> miette::Result<Self> {
        let policy = PickPolicy::from_config_with_extra_excludes(
            state.config,
            observer.minimum_release_age_exclude_override().as_deref(),
        )
        .map_err(miette::Report::new)?;
        let resolver = create_configured_registry_resolver(
            state.config,
            Arc::clone(&state.http_client),
            &policy,
        )
        .map_err(miette::Report::new)?;
        Ok(Self {
            resolver,
            update_options: ResolveOptions {
                policy: ResolutionPolicyOptions {
                    published_by: policy.published_by,
                    published_by_exclude: policy.published_by_exclude,
                    package_version_guard: observer.package_version_guard(),
                    ..trust_gate(state.config)?
                },
                ..ResolveOptions::default()
            },
            overrider: overrider(state, lockfile)?,
            picks: HashMap::new(),
        })
    }

    /// Looks up the `requests` not looked up yet.
    pub(super) async fn load(&mut self, requests: impl IntoIterator<Item = Request>) {
        let missing: HashSet<Request> = requests
            .into_iter()
            .filter(|request| !self.picks.contains_key(request))
            .collect();
        let this = &*self;
        let loaded: Vec<_> = stream::iter(missing)
            .map(|request| async move {
                let pick = this.pick(&request).await;
                (request, pick)
            })
            .buffer_unordered(CONCURRENT_LOOKUPS)
            .collect()
            .await;
        self.picks.extend(loaded);
    }

    /// The pick for a loaded `request`. `None` when the registry has none,
    /// so a dependency that cannot be looked up is left as it is locked.
    pub(super) fn get(&self, request: &Request) -> Option<&Pick> {
        self.picks.get(request)?.as_ref()
    }

    async fn pick(&self, request: &Request) -> Option<Pick> {
        let locked_options = ResolveOptions::default();
        let (alias, specifier, options) = match request {
            Request::Locked { name, specifier } => (name, specifier, &locked_options),
            Request::Declared { alias, specifier } => (alias, specifier, &self.update_options),
        };
        let wanted = WantedDependency {
            alias: Some(alias.clone()),
            bare_specifier: Some(specifier.clone()),
            ..WantedDependency::default()
        };
        let package = match self.resolver.resolve(&wanted, options).await {
            Ok(result) => result.package,
            Err(error) => {
                tracing::debug!(target: "pnpm_cli", %error, alias, specifier, "no pick to fix a vulnerability with");
                return None;
            }
        };
        let name_ver = package.name_ver?;
        let manifest = package.manifest?;
        Some(Pick {
            name: name_ver.name.to_string(),
            version: name_ver.suffix,
            manifest: match &self.overrider {
                Some(overrider) => overrider.apply_to_arc(manifest, None),
                None => manifest,
            },
        })
    }
}

fn overrider(state: &State, lockfile: &Lockfile) -> miette::Result<Option<VersionsOverrider>> {
    let Some(overrides) = lockfile.overrides.as_ref() else {
        return Ok(None);
    };
    let catalogs = configured_catalogs(state.config)?;
    let overrides = parse_overrides_iter(overrides.iter(), &catalogs).map_err(miette::Report::new)?;
    Ok(Some(VersionsOverrider::new(&overrides, state.lockfile_dir()).with_catalogs(&catalogs)))
}
