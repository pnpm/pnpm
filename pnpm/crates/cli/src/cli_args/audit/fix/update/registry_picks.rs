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
use miette::IntoDiagnostic;
use node_semver::Version;
use pnpm_hooks::HookContext;
use pnpm_lockfile::PkgName;
use pnpm_package_manager::{
    PickPolicy,
    ResolutionObserver,
    create_configured_registry_resolver,
    dependency_manifest_hooks,
    load_install_pnpmfiles,
};
use pnpm_resolving_default_resolver::{
    DefaultResolver,
    SpecNotSupportedByAnyResolverError,
};
use pnpm_resolving_deps_resolver::ManifestTransformHooks;
use pnpm_resolving_resolver_base::{
    ResolutionPolicyOptions,
    ResolveOptions,
    ResolveResult,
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

const CONCURRENT_LOOKUPS: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Request {
    /// The version the lockfile holds, which no resolution policy applies to.
    Locked { name: PkgName, specifier: String },
    /// The version an update picks for a declared dependency.
    Declared { alias: PkgName, specifier: String },
}

pub(super) struct Pick {
    pub(super) name: PkgName,
    pub(super) version: Version,
    manifest: Arc<Value>,
}

impl Pick {
    /// The dependencies the package installs, by alias. An entry of
    /// `optionalDependencies` replaces the same one of `dependencies`.
    pub(super) fn dependencies(&self) -> HashMap<PkgName, DeclaredDependency<'_>> {
        [("dependencies", false), ("optionalDependencies", true)]
            .into_iter()
            .filter_map(|(field, optional)| {
                Some((self.manifest.get(field)?.as_object()?, optional))
            })
            .flat_map(|(entries, optional)| {
                entries
                    .iter()
                    .map(move |entry| (entry, optional))
            })
            .filter_map(|((alias, specifier), optional)| {
                let specifier = specifier.as_str()?;
                Some((alias.parse().ok()?, DeclaredDependency { specifier, optional }))
            })
            .collect()
    }
}

pub(super) enum Lookup {
    Picked(Pick),
    /// The registry has no version to pick. The install skips the dependency
    /// when it is optional.
    Unavailable,
    /// The install would fail on the dependency.
    Rejected,
    /// A source other than a registry, such as Git.
    Exotic,
}

#[derive(Clone, Copy)]
pub(super) struct DeclaredDependency<'a> {
    pub(super) specifier: &'a str,
    pub(super) optional: bool,
}

/// The picks the update would make, under its own version guard and
/// policies, with the manifests as the install would read them.
pub(super) struct RegistryPicks {
    resolver: DefaultResolver,
    update_options: ResolveOptions,
    accepts_violations: bool,
    blocks_exotic: bool,
    manifest_hooks: ManifestTransformHooks,
    lookups: HashMap<Request, Lookup>,
}

impl RegistryPicks {
    pub(super) fn new(state: &State, observer: &dyn ResolutionObserver) -> miette::Result<Self> {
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
            accepts_violations: !state.config.resolved_minimum_release_age_strict(),
            blocks_exotic: state.config.block_exotic_subdeps,
            manifest_hooks: manifest_hooks(state)?,
            lookups: HashMap::new(),
        })
    }

    pub(super) async fn load(&mut self, requests: impl IntoIterator<Item = Request>) {
        let missing: HashSet<Request> = requests
            .into_iter()
            .filter(|request| !self.lookups.contains_key(request))
            .collect();
        let this = &*self;
        let loaded: Vec<_> = stream::iter(missing)
            .map(|request| async move {
                let lookup = this.look_up(&request).await;
                (request, lookup)
            })
            .buffer_unordered(CONCURRENT_LOOKUPS)
            .collect()
            .await;
        self.lookups.extend(loaded);
    }

    /// The pick for a loaded `request`, if it has one.
    pub(super) fn get(&self, request: &Request) -> Option<&Pick> {
        match self.lookup(request) {
            Lookup::Picked(pick) => Some(pick),
            Lookup::Unavailable | Lookup::Rejected | Lookup::Exotic => None,
        }
    }

    pub(super) fn lookup(&self, request: &Request) -> &Lookup {
        self.lookups.get(request).unwrap_or(&Lookup::Unavailable)
    }

    async fn look_up(&self, request: &Request) -> Lookup {
        let locked_options = ResolveOptions::default();
        let (alias, specifier, options) = match request {
            Request::Locked { name, specifier } => (name, specifier, &locked_options),
            Request::Declared { alias, specifier } => (alias, specifier, &self.update_options),
        };
        let wanted = WantedDependency {
            alias: Some(alias.to_string()),
            bare_specifier: Some(specifier.clone()),
            ..WantedDependency::default()
        };
        match self.resolver.resolve(&wanted, options).await {
            Ok(result) => self.judge(result).await,
            Err(error) if error.is::<SpecNotSupportedByAnyResolverError>() => self.exotic(),
            Err(error) => {
                tracing::debug!(target: "pnpm_cli", %error, %alias, specifier, "no version to pick");
                Lookup::Unavailable
            }
        }
    }

    async fn judge(&self, result: ResolveResult) -> Lookup {
        if result.policy_violation.is_some() && !self.accepts_violations {
            return Lookup::Rejected;
        }
        let (Some(name_ver), Some(manifest)) = (result.package.name_ver, result.package.manifest)
        else {
            return self.exotic();
        };
        match self.manifest_hooks.apply(manifest, HookContext::silent).await {
            Ok(manifest) => {
                Lookup::Picked(Pick { name: name_ver.name, version: name_ver.suffix, manifest })
            }
            Err(error) => {
                tracing::debug!(target: "pnpm_cli", %error, "a hook failed on a pick");
                Lookup::Rejected
            }
        }
    }

    fn exotic(&self) -> Lookup {
        if self.blocks_exotic { Lookup::Rejected } else { Lookup::Exotic }
    }
}

fn manifest_hooks(state: &State) -> miette::Result<ManifestTransformHooks> {
    let lockfile_dir = state.lockfile_dir();
    let pnpmfile = if state.config.ignore_pnpmfile {
        None
    } else {
        load_install_pnpmfiles(state.config, lockfile_dir).into_diagnostic()?
    };
    let catalogs = configured_catalogs(state.config)?;
    dependency_manifest_hooks(state.config, &catalogs, lockfile_dir, pnpmfile)
        .map_err(miette::Report::new)
}
