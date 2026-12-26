//! The dependents that keep an `audit --fix update` from a safe version.

use super::{
    super::super::{
        deprecations::installed_package,
        package_semver,
        report::AdvisoryId,
        satisfies_including_prerelease,
    },
    registry_picks::{
        Lookup,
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
    RegistryContext,
    ResolvedDependencySpec,
};
use pnpm_matcher::Matcher;
use pnpm_resolving_deps_resolver::{
    locked_child_admits,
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
    by_package: HashMap<PackageKey, HashSet<(PkgName, Dependent)>>,
    locked_by_name: HashMap<&'a PkgName, HashSet<PackageKey>>,
}

impl<'a> Dependents<'a> {
    pub(super) fn new(lockfile: &'a Lockfile) -> Self {
        let mut by_package: HashMap<PackageKey, HashSet<(PkgName, Dependent)>> = HashMap::new();
        let mut locked_by_name: HashMap<&PkgName, HashSet<PackageKey>> = HashMap::new();
        for (alias, dependency) in project_dependencies(lockfile) {
            let Some(key) = dependency.version.resolved_key(alias) else { continue };
            let Some(specifier) = declared_specifier(lockfile, alias, dependency) else {
                continue;
            };
            by_package
                .entry(key.without_peer())
                .or_default()
                .insert((alias.clone(), Dependent::Project { specifier }));
        }
        for (dependent, snapshot) in lockfile.snapshots.iter().flatten() {
            locked_by_name
                .entry(&dependent.name)
                .or_default()
                .insert(dependent.without_peer());
            let children = [&snapshot.dependencies, &snapshot.optional_dependencies];
            for (alias, reference) in children.into_iter().flatten().flatten() {
                let Some(key) = reference.resolve(alias) else { continue };
                by_package
                    .entry(key.without_peer())
                    .or_default()
                    .insert((alias.clone(), Dependent::Package(dependent.without_peer())));
            }
        }
        Self { lockfile, by_package, locked_by_name }
    }

    fn of(&self, package: &PackageKey) -> impl Iterator<Item = &(PkgName, Dependent)> {
        self.by_package
            .get(package)
            .into_iter()
            .flatten()
    }

    /// `packages` and everything that leads to them.
    fn leading_to(&self, packages: &[PackageKey]) -> HashSet<PackageKey> {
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
        seen.into_iter().cloned().collect()
    }

    fn locked_request(&self, package: &PackageKey) -> Option<Request> {
        let installed = installed_package(package, self.lockfile.packages.as_ref()?)?;
        Some(Request::Locked { name: package.name.clone(), specifier: installed.specifier })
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
    pub(super) name: &'a PkgName,
    pub(super) ranges: &'a [(AdvisoryId, Range)],
}

impl Vulnerable<'_> {
    fn covers(self, name: &PkgName, version: &Version) -> bool {
        name == self.name
            && self.ranges.iter().any(|(_, range)| satisfies_including_prerelease(version, range))
    }
}

/// Walks from the locked versions of one vulnerable package towards the
/// projects, past every dependent that no safe version can reach.
pub(super) struct BlockingDependents<'a> {
    vulnerable: Vulnerable<'a>,
    dependents: &'a Dependents<'a>,
    picks: &'a mut RegistryPicks,
    scope: &'a UpdateScope,
    /// The locked packages that lead to the vulnerable versions.
    leading: HashSet<PackageKey>,
    /// Each dependent that admits no safe version, with the locked packages
    /// it holds back.
    blocked_by: HashMap<PackageKey, Vec<PackageKey>>,
}

/// What the configuration says about the packages an update may move.
pub(super) struct UpdateScope {
    /// `updateConfig.ignoreDependencies`.
    pub(super) ignored: Option<Matcher>,
    pub(super) registries: RegistryContext,
}

/// A runtime depends on no npm package.
const RUNTIME_SCHEME: &str = "runtime:";

/// A dependency to follow below a pick.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Followed {
    request: Request,
    /// Whether it is reached through an optional dependency. The install
    /// drops an optional subtree it cannot resolve.
    optional: bool,
}

/// A declaration of the locked `package`.
struct Declaration {
    package: PackageKey,
    /// `None` when a project declares it.
    dependent: Option<PackageKey>,
    request: Request,
}

impl<'a> BlockingDependents<'a> {
    pub(super) fn new(
        vulnerable: Vulnerable<'a>,
        dependents: &'a Dependents<'a>,
        picks: &'a mut RegistryPicks,
        scope: &'a UpdateScope,
    ) -> Self {
        Self {
            vulnerable,
            dependents,
            picks,
            scope,
            leading: HashSet::new(),
            blocked_by: HashMap::new(),
        }
    }

    /// The locked packages to re-resolve along with the `locked` versions of
    /// the vulnerable package: each dependent whose newer in-range version
    /// admits a safe version, and the dependents between the two.
    pub(super) async fn find(mut self, locked: Vec<PackageKey>) -> HashSet<PackageKey> {
        self.leading = self.dependents.leading_to(&locked);
        let mut movable = Vec::new();
        let mut seen: HashSet<PackageKey> = locked.iter().cloned().collect();
        let mut level = locked;
        while !level.is_empty() {
            let mut next = Vec::new();
            for declaration in self.declarations(&level).await {
                if self.admits_fix(&declaration).await {
                    movable.push(declaration.package);
                    continue;
                }
                let Some(dependent) = declaration.dependent else { continue };
                next.extend(seen.insert(dependent.clone()).then(|| dependent.clone()));
                self.blocked_by
                    .entry(dependent)
                    .or_default()
                    .push(declaration.package);
            }
            level = next;
        }
        with_blocked(movable, &self.blocked_by)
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
                        let specifier = manifest.dependencies().get(alias)?.specifier;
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
    async fn admits_fix(&mut self, declaration: &Declaration) -> bool {
        let Some(pick) = self.picks.get(&declaration.request) else { return false };
        let is_dependent = declaration.package.name != *self.vulnerable.name;
        let moves_forward = declaration.package.suffix
            .registry_version()
            .is_some_and(|locked| pick.version > *locked);
        if is_dependent && (!moves_forward || self.is_ignored(&declaration.package)) {
            return false;
        }
        self.reaches_no_vulnerable_pick(declaration.request.clone()).await
    }

    async fn reaches_no_vulnerable_pick(&mut self, request: Request) -> bool {
        let root = Followed { request, optional: false };
        let mut seen = HashSet::from([root.clone()]);
        let mut level = vec![root];
        while !level.is_empty() {
            self.picks.load(level.iter().map(|followed| followed.request.clone())).await;
            let mut next = Vec::new();
            for followed in &level {
                let Some(children) = self.children_of(followed) else { return false };
                next.extend(
                    children
                        .into_iter()
                        .filter(|child| seen.insert(child.clone())),
                );
            }
            level = next;
        }
        true
    }

    /// The dependencies to follow below `followed`. `None` when its pick is
    /// vulnerable, or the install would fail on it.
    fn children_of(&self, followed: &Followed) -> Option<Vec<Followed>> {
        let pick = match self.picks.lookup(&followed.request) {
            Lookup::Picked(pick) => pick,
            Lookup::Unavailable => return followed.optional.then(Vec::new),
            Lookup::Rejected => return None,
        };
        if self.vulnerable.covers(&pick.name, &pick.version) {
            return None;
        }
        let children = pick
            .dependencies()
            .into_iter()
            .filter(|(_, dependency)| !dependency.specifier.starts_with(RUNTIME_SCHEME))
            .filter_map(|(alias, dependency)| {
                self.follow(alias, dependency.specifier, followed.optional || dependency.optional)
            })
            .collect();
        Some(children)
    }

    /// What the update resolves a dependency of a pick to. It prefers a
    /// locked version the specifier admits, unless it re-resolves that
    /// version. `None` for a locked version that does not lead to a
    /// vulnerable one.
    ///
    /// The install does not skip an optional dependency that a locked version
    /// satisfies.
    fn follow(&self, alias: PkgName, specifier: &str, optional: bool) -> Option<Followed> {
        let admitted = self.admitted_locked_versions(&alias, specifier);
        let leading: Vec<_> = admitted
            .iter()
            .filter(|key| self.leading.contains(**key))
            .collect();
        if leading.is_empty() && !admitted.is_empty() {
            return None;
        }
        let request = leading
            .into_iter()
            .filter(|key| key.name != *self.vulnerable.name)
            .filter(|key| self.is_ignored(key))
            .max_by_key(|key| key.suffix.registry_version())
            .and_then(|key| self.dependents.locked_request(key))
            .unwrap_or_else(|| Request::Declared { alias, specifier: specifier.to_string() });
        Some(Followed { request, optional: optional && admitted.is_empty() })
    }

    fn admitted_locked_versions(&self, alias: &PkgName, specifier: &str) -> Vec<&'a PackageKey> {
        let dependents: &'a Dependents<'a> = self.dependents;
        real_package_name_of(Some(&alias.to_string()), Some(specifier))
            .map(|name| name.parse::<PkgName>())
            .and_then(Result::ok)
            .and_then(|name| dependents.locked_by_name.get(&name))
            .into_iter()
            .flatten()
            .filter(|key| {
                locked_child_admits(alias, key, specifier, &self.scope.registries).unwrap_or(false)
            })
            .collect()
    }

    /// Whether a pattern matches the package name or an alias a project
    /// declares the package under.
    fn is_ignored(&self, package: &PackageKey) -> bool {
        let Some(ignored) = &self.scope.ignored else { return false };
        ignored.matches(&package.name.to_string())
            || self.dependents
                .of(package)
                .any(|(alias, dependent)| {
                    matches!(dependent, Dependent::Project { .. })
                        && ignored.matches(&alias.to_string())
                })
    }
}

/// The locked versions `vulnerabilities` covers, by package name and
/// peer-stripped key.
pub(super) fn vulnerable_locked_versions<'a>(
    lockfile: &'a Lockfile,
    vulnerabilities: &HashMap<String, Vec<(AdvisoryId, Range)>>,
) -> HashMap<&'a PkgName, HashMap<PackageKey, Version>> {
    let mut locked: HashMap<&PkgName, HashMap<PackageKey, Version>> = HashMap::new();
    for key in lockfile.snapshots
        .iter()
        .flatten()
        .map(|(key, _)| key)
    {
        let Some(ranges) = vulnerabilities.get(&key.name.to_string()) else { continue };
        let vulnerable = Vulnerable { name: &key.name, ranges };
        if let Some(version) = package_semver(key, lockfile.packages.as_ref())
            && vulnerable.covers(&key.name, &version)
        {
            locked
                .entry(&key.name)
                .or_default()
                .insert(key.without_peer(), version);
        }
    }
    locked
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
