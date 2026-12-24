//! The dependents that keep an `audit --fix update` from a safe version.

use super::{
    super::super::{
        deprecations::installed_package,
        package_semver,
        report::AdvisoryId,
        satisfies_including_prerelease,
    },
    registry_picks::{
        Pick,
        RegistryPicks,
        Request,
    },
};
use node_semver::{
    Range,
    Version,
};
use pnpm_catalogs_protocol_parser::parse_catalog_protocol;
use pnpm_lockfile::{
    Lockfile,
    PackageKey,
    PkgName,
    ResolvedDependencySpec,
};
use pnpm_matcher::Matcher;
use pnpm_resolving_deps_resolver::{
    UpdateTargets,
    real_package_name_of,
};
use std::collections::{
    HashMap,
    HashSet,
};

/// Who declares a locked dependency, and the specifier it declares when the
/// lockfile records it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Dependent {
    Project { specifier: String },
    Package(PackageKey),
}

/// The dependents of each locked package with the alias they declare it
/// under, by peer-stripped key.
pub(super) struct Dependents<'a> {
    lockfile: &'a Lockfile,
    by_package: HashMap<PackageKey, HashSet<(String, Dependent)>>,
}

impl<'a> Dependents<'a> {
    pub(super) fn new(lockfile: &'a Lockfile) -> Self {
        let mut by_package: HashMap<PackageKey, HashSet<(String, Dependent)>> = HashMap::new();
        for (alias, dependency) in project_dependencies(lockfile) {
            let Some(key) = dependency.version.resolved_key(alias) else { continue };
            let Some(specifier) = declared_specifier(lockfile, alias, dependency) else {
                continue;
            };
            by_package
                .entry(key.without_peer())
                .or_default()
                .insert((alias.to_string(), Dependent::Project { specifier }));
        }
        for (dependent, snapshot) in lockfile.snapshots.iter().flatten() {
            let children = [&snapshot.dependencies, &snapshot.optional_dependencies];
            for (alias, reference) in children.into_iter().flatten().flatten() {
                let Some(key) = reference.resolve(alias) else { continue };
                by_package
                    .entry(key.without_peer())
                    .or_default()
                    .insert((alias.to_string(), Dependent::Package(dependent.without_peer())));
            }
        }
        Self { lockfile, by_package }
    }

    fn of(&self, package: &PackageKey) -> impl Iterator<Item = &(String, Dependent)> {
        self.by_package
            .get(package)
            .into_iter()
            .flatten()
    }

    /// The names of `packages` and of everything that leads to them.
    fn names_leading_to(&self, packages: &[PackageKey]) -> HashSet<String> {
        let mut seen: HashSet<&PackageKey> = packages.iter().collect();
        let mut pending: Vec<&PackageKey> = packages.iter().collect();
        while let Some(package) = pending.pop() {
            for (_, dependent) in self.of(package) {
                if let Dependent::Package(dependent) = dependent
                    && seen.insert(dependent)
                {
                    pending.push(dependent);
                }
            }
        }
        seen.into_iter()
            .map(|package| package.name.to_string())
            .collect()
    }

    fn locked_request(&self, package: &PackageKey) -> Option<Request> {
        let installed = installed_package(package, self.lockfile.packages.as_ref()?)?;
        Some(Request::Locked { name: installed.name, specifier: installed.specifier })
    }
}

fn project_dependencies(
    lockfile: &Lockfile,
) -> impl Iterator<Item = (&PkgName, &ResolvedDependencySpec)> {
    lockfile.importers
        .values()
        .flat_map(|project| {
            [&project.dependencies, &project.dev_dependencies, &project.optional_dependencies]
        })
        .flatten()
        .flatten()
}

/// What the project declares for `alias`, with a `catalog:` specifier
/// replaced by the entry it names.
fn declared_specifier(
    lockfile: &Lockfile,
    alias: &PkgName,
    dependency: &ResolvedDependencySpec,
) -> Option<String> {
    let Some(catalog) = parse_catalog_protocol(&dependency.specifier) else {
        return Some(dependency.specifier.clone());
    };
    let entry = lockfile.catalogs
        .as_ref()?
        .get(catalog)?
        .get(&alias.to_string())?;
    Some(entry.specifier.clone())
}

/// The vulnerable versions of one package.
#[derive(Clone, Copy)]
pub(super) struct Vulnerable<'a> {
    pub(super) name: &'a str,
    pub(super) ranges: &'a [(AdvisoryId, Range)],
}

impl Vulnerable<'_> {
    fn covers(self, name: &str, version: &Version) -> bool {
        name == self.name
            && self.ranges.iter().any(|(_, range)| satisfies_including_prerelease(version, range))
    }
}

/// Walks from the locked versions of one vulnerable package towards the
/// projects, past every dependent that no safe version can reach.
pub(super) struct BlockingDependents<'a> {
    pub(super) vulnerable: Vulnerable<'a>,
    pub(super) dependents: &'a Dependents<'a>,
    pub(super) picks: &'a mut RegistryPicks,
    /// `updateConfig.ignoreDependencies`.
    pub(super) ignored: Option<&'a Matcher>,
}

/// A declaration of the locked `package`.
struct Declaration {
    package: PackageKey,
    /// `None` when a project declares it.
    dependent: Option<PackageKey>,
    request: Request,
}

impl BlockingDependents<'_> {
    /// Adds the vulnerable locked versions to `targets`, and the dependents
    /// [`Self::find`] returns for them.
    pub(super) async fn add_targets(self, targets: &mut UpdateTargets) {
        let locked = self.vulnerable_locked_versions();
        for (package, version) in &locked {
            targets.insert_version(package.name.to_string(), version.clone());
        }
        for package in self.find(locked.into_keys().collect()).await {
            if let Some(version) = package.suffix.registry_version() {
                targets.insert_version(package.name.to_string(), version.clone());
            }
        }
    }

    fn vulnerable_locked_versions(&self) -> HashMap<PackageKey, Version> {
        let lockfile = self.dependents.lockfile;
        lockfile.snapshots
            .iter()
            .flatten()
            .filter_map(|(key, _)| {
                let version = package_semver(key, lockfile.packages.as_ref())?;
                self.vulnerable
                    .covers(&key.name.to_string(), &version)
                    .then(|| (key.without_peer(), version))
            })
            .collect()
    }

    /// The locked packages to re-resolve along with the `locked` versions of
    /// the vulnerable package: each dependent whose newer in-range version
    /// admits a safe version, and the dependents between the two.
    async fn find(mut self, locked: Vec<PackageKey>) -> HashSet<PackageKey> {
        let leading = self.dependents.names_leading_to(&locked);
        let mut movable = Vec::new();
        let mut blocked_by: HashMap<PackageKey, Vec<PackageKey>> = HashMap::new();
        let mut seen: HashSet<PackageKey> = locked.iter().cloned().collect();
        let mut level = locked;
        while !level.is_empty() {
            let mut next = Vec::new();
            for declaration in self.declarations(&level).await {
                if self.admits_fix(&declaration, &leading).await {
                    movable.push(declaration.package);
                    continue;
                }
                let Some(dependent) = declaration.dependent else { continue };
                next.extend(seen.insert(dependent.clone()).then(|| dependent.clone()));
                blocked_by
                    .entry(dependent)
                    .or_default()
                    .push(declaration.package);
            }
            level = next;
        }
        with_blocked(movable, &blocked_by)
            .into_iter()
            .filter(|package| !self.is_ignored(package))
            .collect()
    }

    /// The declarations of `packages`, with their picks loaded. A peer
    /// dependency is not one, because the package that provides it declares
    /// it.
    async fn declarations(&mut self, packages: &[PackageKey]) -> Vec<Declaration> {
        let declared: Vec<_> = packages
            .iter()
            .flat_map(|package| {
                self.dependents
                    .of(package)
                    .map(move |(alias, dependent)| (package, alias, dependent))
            })
            .collect();
        let dependents = declared
            .iter()
            .filter_map(|(_, _, dependent)| match dependent {
                Dependent::Package(dependent) => self.dependents.locked_request(dependent),
                Dependent::Project { .. } => None,
            });
        self.picks.load(dependents).await;
        let declarations: Vec<Declaration> = declared
            .into_iter()
            .filter_map(|(package, alias, dependent)| {
                let (specifier, dependent) = match dependent {
                    Dependent::Project { specifier } => (specifier.clone(), None),
                    Dependent::Package(dependent) => {
                        let manifest = self.picks.get(&self.dependents.locked_request(dependent)?)?;
                        let specifier = *manifest.dependencies().get(alias.as_str())?;
                        (specifier.to_string(), Some(dependent.clone()))
                    }
                };
                let request = Request::Declared { alias: alias.clone(), specifier };
                Some(Declaration { package: package.clone(), dependent, request })
            })
            .collect();
        let requests = declarations.iter().map(|declaration| declaration.request.clone());
        self.picks.load(requests).await;
        declarations
    }

    /// Whether re-resolving the declaration leaves nothing vulnerable below
    /// it. A dependent only moves to a newer version.
    async fn admits_fix(&mut self, declaration: &Declaration, leading: &HashSet<String>) -> bool {
        let Some(pick) = self.picks.get(&declaration.request) else { return false };
        let is_dependent =
            declaration.package.name.to_string() != self.vulnerable.name;
        let moves_forward = declaration.package.suffix
            .registry_version()
            .is_some_and(|locked| pick.version > *locked);
        if is_dependent && (!moves_forward || self.is_ignored(&declaration.package)) {
            return false;
        }
        self.reaches_no_vulnerable_pick(declaration.request.clone(), leading).await
    }

    /// Follows only the dependencies in `leading`, the names the lockfile
    /// reaches the vulnerable package through.
    async fn reaches_no_vulnerable_pick(
        &mut self,
        request: Request,
        leading: &HashSet<String>,
    ) -> bool {
        let mut seen = HashSet::from([request.clone()]);
        let mut level = vec![request];
        while !level.is_empty() {
            self.picks.load(level.iter().cloned()).await;
            let mut next = Vec::new();
            for request in &level {
                let Some(pick) = self.picks.get(request) else { return false };
                if self.vulnerable.covers(&pick.name, &pick.version) {
                    return false;
                }
                next.extend(requests_for(pick, leading).filter(|child| seen.insert(child.clone())));
            }
            level = next;
        }
        true
    }

    fn is_ignored(&self, package: &PackageKey) -> bool {
        self.ignored.is_some_and(|ignored| ignored.matches(&package.name.to_string()))
    }
}

/// The dependencies of `pick` on the packages named in `names`.
fn requests_for(pick: &Pick, names: &HashSet<String>) -> impl Iterator<Item = Request> {
    pick.dependencies()
        .into_iter()
        .filter(|(alias, specifier)| {
            real_package_name_of(Some(alias), Some(specifier))
                .is_some_and(|name| names.contains(name.as_ref()))
        })
        .map(|(alias, specifier)| Request::Declared {
            alias: alias.to_string(),
            specifier: specifier.to_string(),
        })
}

/// `packages` and what each of them was found to block, all the way down to
/// the vulnerable package. The lockfile's own versions are preferred, so a
/// blocked package left out would keep its version under a dependent that
/// moved.
fn with_blocked(
    packages: Vec<PackageKey>,
    blocked_by: &HashMap<PackageKey, Vec<PackageKey>>,
) -> HashSet<PackageKey> {
    let mut found = HashSet::new();
    let mut pending = packages;
    while let Some(package) = pending.pop() {
        if found.contains(&package) {
            continue;
        }
        pending.extend(
            blocked_by
                .get(&package)
                .into_iter()
                .flatten()
                .cloned(),
        );
        found.insert(package);
    }
    found
}
