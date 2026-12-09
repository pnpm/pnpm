const SAVED_LOCKFILE: (&str, &str) = ("pnpm-lock.yaml", ".saved-pnpm-lock.yaml");
const SAVED_PACKAGE_JSON: (&str, &str) = ("package.json", ".saved-package.json");

use clap::ValueEnum;

/// Slug shape: `<linker>.<action>.<cache state>.<store state>`. Dots
/// separate the four axes that the bench varies, so charts and
/// dashboards can group by leading segment (`isolated-linker.*`,
/// `gvs-linker.*`, future `hoisted-linker.*` / `pnp-linker.*`).
///
/// A `fresh-*` action starts with `node_modules` wiped; the
/// `repeat-install` action starts with it populated and up to date, so
/// it measures the repeat-install short-circuit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum BenchmarkScenario {
    /// No lockfile, cold cache + cold store. Mirrors `pnpm install` with nothing on disk.
    #[value(name = "isolated-linker.fresh-install.cold-cache.cold-store")]
    IsolatedFreshInstallColdCacheColdStore,
    /// Frozen lockfile, cold cache + cold store, **and a cold pnpr cache**: the
    /// tarball-serving mock starts empty each iteration and re-fetches every
    /// tarball from a warm local origin, so the install exercises the proxy's
    /// cold download/serve path. Frozen on purpose:
    /// no resolution, so the cold path is *just* tarball serving with no
    /// packument-fetch noise, and both the direct and pnpr arms measure it.
    #[value(name = "isolated-linker.fresh-restore.cold-cache.cold-store.cold-pnpr")]
    IsolatedFreshRestoreColdCacheColdStoreColdPnpr,
    /// No lockfile, hot cache + hot store. Resolves everything against an already-populated store.
    #[value(name = "isolated-linker.fresh-install.hot-cache.hot-store")]
    IsolatedFreshInstallHotCacheHotStore,
    /// No lockfile, cold cache + **hot** store. Isolates resolution: the
    /// client must re-resolve the whole tree (cold packument cache → a
    /// fetch waterfall over the registry link) but every tarball is
    /// already in the store, so no download dominates and hides it. This
    /// is the scenario that exposes pnpr's core win, a direct install
    /// pays the full cold resolution while pnpr offloads it to its warm
    /// server.
    #[value(name = "isolated-linker.fresh-install.cold-cache.hot-store")]
    IsolatedFreshInstallColdCacheHotStore,
    /// The cold-cache + hot-store fresh install, with every pnpr server
    /// restarted with an empty cache before each iteration, so pnpr resolves
    /// from cold packuments instead of answering from its resolution cache:
    /// the first request after a deploy, or for a tree the server has never
    /// resolved.
    #[value(name = "isolated-linker.fresh-install.cold-cache.hot-store.cold-pnpr-resolve")]
    IsolatedFreshInstallColdCacheHotStoreColdPnprResolve,
    /// Frozen lockfile, cold cache + cold store. The typical CI shape.
    #[value(name = "isolated-linker.fresh-restore.cold-cache.cold-store")]
    IsolatedFreshRestoreColdCacheColdStore,
    /// Frozen lockfile, hot cache + hot store. The repeat-headless-install shape.
    #[value(name = "isolated-linker.fresh-restore.hot-cache.hot-store")]
    IsolatedFreshRestoreHotCacheHotStore,
    /// Populated, up-to-date `node_modules` + lockfile, hot cache + hot
    /// store: the plain repeat `pnpm install` in a current tree, measuring
    /// the up-to-date short-circuit. Nothing is wiped between iterations.
    #[value(name = "isolated-linker.repeat-install.hot-cache.hot-store")]
    IsolatedRepeatInstallHotCacheHotStore,
    /// Same populated repeat install with `cache-dir` wiped per iteration:
    /// the up-to-date answer must be reached without any metadata (or
    /// verification-cache) reads.
    #[value(name = "isolated-linker.repeat-install.cold-cache.hot-store")]
    IsolatedRepeatInstallColdCacheHotStore,
    /// `pnpm add <dep>` against an existing lockfile, hot cache + hot store.
    #[value(name = "isolated-linker.fresh-add-dep.hot-cache.hot-store")]
    IsolatedFreshAddDepHotCacheHotStore,
    /// Hot metadata mirror, fully offline resolution, no linking: the
    /// measured command is `install --offline --lockfile-only` with
    /// `pnpm-lock.yaml` removed per iteration, so every timed run
    /// re-resolves the whole tree from the on-disk packument mirror.
    /// With no network and no materialization, mirror reads and
    /// packument parsing dominate, the series that guards offline /
    /// prefer-offline resolution (e.g. the disk-to-memory metadata
    /// promotion). The measured command can't prime the mirror itself
    /// (`--offline` fails on a cold one), so an online pre-warm pass
    /// runs first.
    #[value(name = "isolated-linker.fresh-resolve.hot-cache.offline")]
    IsolatedFreshResolveHotCacheOffline,
    /// Bit-style peer-heavy dependency DAG whose shared subgraphs expand into
    /// many peer-resolution occurrences. Like the regular fresh-resolve
    /// scenario, the timed command resolves offline from a hot metadata mirror
    /// with no lockfile or linking, isolating peer discovery and resolution.
    #[value(name = "isolated-linker.peer-heavy-resolve.hot-cache.offline")]
    IsolatedPeerHeavyResolveHotCacheOffline,
    /// Generated workspace whose projects link the whole next level through
    /// `workspace:*` and declare a peer their consumers provide, so hundreds
    /// of importers share the same linked subgraphs. The timed command
    /// resolves offline with no lockfile and no linking, and the fixture
    /// names no registry package, which leaves the install's peer report
    /// walking the `link:` graph as the only variable cost. The series that
    /// guards that walk against re-traversing a shared workspace package
    /// once per importer that reaches it (pnpm/pnpm#14906).
    #[value(name = "isolated-linker.linked-workspace-resolve.hot-cache.offline")]
    IsolatedLinkedWorkspaceResolveHotCacheOffline,
    /// Generated workspace of many projects that all resolve one registry
    /// package whose packument is tens of megabytes, the shape of
    /// pnpm/pnpm#13077, where concurrent importers each re-serialized the
    /// same packument and exhausted the heap. Like the other generated
    /// fixtures, the timed command resolves offline with no lockfile and no
    /// linking, so resolution of the heavy packument is the only variable
    /// cost; pair it with `--measure-memory` to record the peak RSS the
    /// fan-out produces. Requires `--registry=verdaccio`: the fixture's
    /// packument is seeded into the shared mock's storage.
    #[value(name = "isolated-linker.workspace-heavy-resolve.hot-cache.offline")]
    IsolatedWorkspaceHeavyResolveHotCacheOffline,
    /// Frozen lockfile, hot cache + hot store, `enableGlobalVirtualStore: true` with a pre-warmed GVS.
    #[value(name = "gvs-linker.fresh-restore.hot-cache.hot-store")]
    GvsFreshRestoreHotCacheHotStore,
    /// Frozen repeat install of a populated injected workspace package with many small files.
    #[value(name = "isolated-linker.injected-workspace-repeat-install.hot-cache.hot-store")]
    IsolatedInjectedWorkspaceRepeatInstallHotCacheHotStore,
    /// Store-only install (`enableModulesDir: false`) against a lockfile
    /// whose importer lacks the direct dependencies that have peers, cold
    /// cache + hot store. The shape of `pnpm install` after dependencies
    /// were added to `package.json` by hand: the missing direct
    /// dependencies resolve from the registry and land on versions the
    /// lockfile's package graph still holds, so the walk takes their
    /// subtrees from the lockfile. With the metadata cache wiped per
    /// iteration every package the walk does resolve costs a registry
    /// round trip, which is what makes the subtrees the lockfile spares
    /// show in the timing; the lockfile is trusted so that its
    /// supply-chain verification does not fetch every packument first.
    /// Nothing is linked, so the rest of the timed work is the check that
    /// the store holds every package's files, read through a per-file
    /// store index (`storeIndexFormat: files`), the format a store shared
    /// between machines uses.
    #[value(name = "store-only.unlocked-direct-deps.cold-cache.hot-store")]
    StoreOnlyUnlockedDepsColdCacheHotStore,
    /// Frozen repeat install of a populated Cargo workspace (`cargo.enabled: true`)
    /// with crates already materialized in `<storeDir>/v11/crates/` and linked into
    /// `.pnpm/crates/crates-io`.
    #[value(name = "cargo.repeat-install.hot-cache.hot-store")]
    CargoRepeatInstallHotCacheHotStore,
}

/// A pnpr-side cache a scenario empties before every iteration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColdPnprCache {
    /// The per-revision tarball-serving mock empties its cache and refetches
    /// every tarball from the warm origin.
    Tarballs,
    /// Every pnpr server restarts with an empty cache. The restart also
    /// drops the in-memory resolution cache that emptying the directory alone
    /// keeps.
    Resolution,
}

/// Per-iteration cleanup applied by hyperfine's `--prepare`.
pub struct Cleanup {
    /// Paths in the bench dir to `rm -rf` before each iteration.
    pub remove: &'static [&'static str],
    /// `(dst, src)` pairs (relative to the bench dir) to `cp` before
    /// each iteration, restores files the install mutates.
    pub restore: &'static [(&'static str, &'static str)],
}

impl Cleanup {
    /// Cleanup for a scenario the install never mutates a tracked file in,
    /// so there is nothing to restore between iterations.
    const fn removing(remove: &'static [&'static str]) -> Self {
        Cleanup { remove, restore: &[] }
    }

    const fn new(
        remove: &'static [&'static str],
        restore: &'static [(&'static str, &'static str)],
    ) -> Self {
        Cleanup { remove, restore }
    }
}

impl BenchmarkScenario {
    /// Install command arguments. The leading subcommand is the first
    /// element (`install` or `add`), followed by any flags.
    pub fn install_args(self) -> &'static [&'static str] {
        match self {
            BenchmarkScenario::IsolatedFreshInstallColdCacheColdStore
            | BenchmarkScenario::IsolatedFreshInstallHotCacheHotStore
            | BenchmarkScenario::IsolatedFreshInstallColdCacheHotStore
            | BenchmarkScenario::IsolatedFreshInstallColdCacheHotStoreColdPnprResolve
            | BenchmarkScenario::IsolatedRepeatInstallHotCacheHotStore
            | BenchmarkScenario::IsolatedRepeatInstallColdCacheHotStore => &["install"],
            BenchmarkScenario::IsolatedFreshRestoreColdCacheColdStore
            | BenchmarkScenario::IsolatedFreshRestoreColdCacheColdStoreColdPnpr
            | BenchmarkScenario::IsolatedFreshRestoreHotCacheHotStore
            | BenchmarkScenario::GvsFreshRestoreHotCacheHotStore
            | BenchmarkScenario::IsolatedInjectedWorkspaceRepeatInstallHotCacheHotStore
            | BenchmarkScenario::CargoRepeatInstallHotCacheHotStore => {
                &["install", "--frozen-lockfile"]
            }
            BenchmarkScenario::IsolatedFreshAddDepHotCacheHotStore => &["add", "is-odd"],
            // Explicit: CI runners set `CI`, where a plain `install` is
            // frozen and would refuse the out-of-date lockfile.
            BenchmarkScenario::StoreOnlyUnlockedDepsColdCacheHotStore => {
                &["install", "--no-frozen-lockfile"]
            }
            BenchmarkScenario::IsolatedFreshResolveHotCacheOffline
            | BenchmarkScenario::IsolatedPeerHeavyResolveHotCacheOffline
            | BenchmarkScenario::IsolatedLinkedWorkspaceResolveHotCacheOffline
            | BenchmarkScenario::IsolatedWorkspaceHeavyResolveHotCacheOffline => {
                &["install", "--offline", "--lockfile-only"]
            }
        }
    }

    /// Untimed install arguments that prepare state the measured command cannot
    /// create, such as cached metadata for offline resolution or a generated
    /// lockfile for a frozen install. `None` uses hyperfine's normal warmup.
    pub fn prewarm_install_args(self) -> Option<&'static [&'static str]> {
        match self {
            BenchmarkScenario::IsolatedInjectedWorkspaceRepeatInstallHotCacheHotStore
            | BenchmarkScenario::CargoRepeatInstallHotCacheHotStore => {
                Some(&["install", "--offline", "--no-frozen-lockfile"])
            }
            BenchmarkScenario::IsolatedFreshResolveHotCacheOffline => Some(&["install"]),
            // These resolution-only fixtures have no fetchable tarballs, so
            // their metadata prewarm must not proceed to fetching or linking.
            BenchmarkScenario::IsolatedPeerHeavyResolveHotCacheOffline
            | BenchmarkScenario::IsolatedWorkspaceHeavyResolveHotCacheOffline => {
                Some(&["install", "--lockfile-only"])
            }
            _ => None,
        }
    }

    /// Return `lockfile=true` or `lockfile=false` for use in generating `.npmrc`.
    pub fn npmrc_lockfile_setting(self) -> &'static str {
        if self.lockfile_enabled() { "lockfile=true" } else { "lockfile=false" }
    }

    /// Whether the lockfile is enabled for this scenario. Mirrored into
    /// `pnpm-workspace.yaml` alongside `.npmrc` so pnpm picks the same
    /// value up regardless of which config source it prefers.
    pub fn lockfile_enabled(self) -> bool {
        match self {
            BenchmarkScenario::IsolatedFreshInstallColdCacheColdStore
            | BenchmarkScenario::IsolatedFreshInstallHotCacheHotStore
            | BenchmarkScenario::IsolatedFreshInstallColdCacheHotStore
            | BenchmarkScenario::IsolatedFreshInstallColdCacheHotStoreColdPnprResolve => false,
            BenchmarkScenario::IsolatedFreshRestoreColdCacheColdStore
            | BenchmarkScenario::IsolatedFreshRestoreColdCacheColdStoreColdPnpr
            | BenchmarkScenario::IsolatedFreshRestoreHotCacheHotStore
            | BenchmarkScenario::IsolatedFreshAddDepHotCacheHotStore
            | BenchmarkScenario::IsolatedFreshResolveHotCacheOffline
            | BenchmarkScenario::IsolatedPeerHeavyResolveHotCacheOffline
            | BenchmarkScenario::IsolatedLinkedWorkspaceResolveHotCacheOffline
            | BenchmarkScenario::IsolatedWorkspaceHeavyResolveHotCacheOffline
            | BenchmarkScenario::GvsFreshRestoreHotCacheHotStore
            | BenchmarkScenario::IsolatedRepeatInstallHotCacheHotStore
            | BenchmarkScenario::IsolatedRepeatInstallColdCacheHotStore
            | BenchmarkScenario::IsolatedInjectedWorkspaceRepeatInstallHotCacheHotStore
            | BenchmarkScenario::StoreOnlyUnlockedDepsColdCacheHotStore
            | BenchmarkScenario::CargoRepeatInstallHotCacheHotStore => true,
        }
    }

    /// Whether to seed a `pnpm-lock.yaml` into the bench dir during
    /// init. The fresh-resolve variant keeps the
    /// lockfile *enabled* but seeds none: a seeded lockfile would let
    /// the online pre-warm pass skip resolution, leaving the metadata
    /// mirror cold for the measured offline runs.
    pub fn seeds_lockfile(self) -> bool {
        self.lockfile_enabled()
            && !self.is_offline_fresh_resolve()
            && !self.uses_injected_workspace_fixture()
            && !self.uses_cargo_workspace_fixture()
    }

    /// The `pnpm-lock.yaml` contents to seed during init, when
    /// [`Self::seeds_lockfile`] says the scenario wants one.
    pub fn lockfile<Text, LoadLockfile>(self, load_lockfile: LoadLockfile) -> Option<String>
    where
        Text: Into<String>,
        LoadLockfile: FnOnce() -> Text,
    {
        self.seeds_lockfile()
            .then(|| load_lockfile().into())
    }

    /// Per-iteration cleanup (paths to remove and saved copies to
    /// restore) applied via hyperfine's `--prepare`.
    pub fn cleanup(self) -> Cleanup {
        match self {
            // `cache-dir` (the packument-metadata mirror) is wiped
            // alongside `store-dir` so a direct fresh install pays the
            // full cold resolution (fetching every packument over the
            // emulated registry link) which is precisely the cost pnpr
            // offloads to its warm server. Without this the mirror
            // stays warm and direct ≈ pnpr.
            Self::IsolatedFreshInstallColdCacheColdStore => Cleanup::new(
                &["node_modules", "pnpm-lock.yaml", "store-dir", "cache-dir"],
                &[SAVED_PACKAGE_JSON],
            ),
            // Keep the running mock's database while emptying its
            // proxy cache, so each iteration refetches tarballs from the origin.
            Self::IsolatedFreshRestoreColdCacheColdStoreColdPnpr => Cleanup::new(
                &["node_modules", "store-dir", "cache-dir", "cold-mock-storage/cache"],
                &[SAVED_LOCKFILE],
            ),
            Self::IsolatedFreshRestoreColdCacheColdStore => {
                Cleanup::new(&["node_modules", "store-dir", "cache-dir"], &[SAVED_LOCKFILE])
            }
            Self::IsolatedFreshRestoreHotCacheHotStore | Self::GvsFreshRestoreHotCacheHotStore => {
                Cleanup::new(&["node_modules"], &[SAVED_LOCKFILE])
            }
            // A repeat install mutates nothing, so nothing is removed or
            // restored, restoring the lockfile would bump its mtime and
            // push every iteration off the pure-mtime fast path into the
            // heavier content re-check. The populated `node_modules` (and
            // workspace state) come from the pre-warm pass.
            Self::IsolatedRepeatInstallHotCacheHotStore
            | Self::IsolatedInjectedWorkspaceRepeatInstallHotCacheHotStore
            | Self::CargoRepeatInstallHotCacheHotStore => Cleanup::removing(&[]),
            Self::IsolatedRepeatInstallColdCacheHotStore => Cleanup::removing(&["cache-dir"]),
            // The install writes the direct dependencies it resolved back
            // into the lockfile; the next iteration must find them missing
            // again, and resolve them against a cold metadata cache.
            // `node_modules` is never created; the warm store stays.
            Self::StoreOnlyUnlockedDepsColdCacheHotStore => {
                Cleanup::new(&["cache-dir"], &[SAVED_LOCKFILE])
            }
            Self::IsolatedFreshAddDepHotCacheHotStore => {
                Cleanup::new(&["node_modules"], &[SAVED_LOCKFILE, SAVED_PACKAGE_JSON])
            }
            Self::IsolatedFreshInstallHotCacheHotStore => {
                Cleanup::new(&["node_modules", "pnpm-lock.yaml"], &[SAVED_PACKAGE_JSON])
            }
            // Cold cache (wipe `cache-dir` → re-resolve from scratch) but
            // hot store (keep `store-dir` → no tarball download). Resolution
            // is the only variable cost, so it can't hide behind downloads.
            Self::IsolatedFreshInstallColdCacheHotStore
            | Self::IsolatedFreshInstallColdCacheHotStoreColdPnprResolve => Cleanup::new(
                &["node_modules", "pnpm-lock.yaml", "cache-dir"],
                &[SAVED_PACKAGE_JSON],
            ),
            // `node_modules` is wiped alongside the lockfile even though
            // `--lockfile-only` never writes it: a populated `node_modules`
            // left by the pre-warm pass lets the install's up-to-date
            // short-circuit skip resolution entirely ("Already up to
            // date"), and the timed runs would measure a no-op. The warm
            // `cache-dir` / `store-dir` the pre-warm populated are the
            // scenario's contract and survive.
            Self::IsolatedFreshResolveHotCacheOffline
            | Self::IsolatedPeerHeavyResolveHotCacheOffline
            | Self::IsolatedLinkedWorkspaceResolveHotCacheOffline
            | Self::IsolatedWorkspaceHeavyResolveHotCacheOffline => {
                Cleanup::removing(&["node_modules", "pnpm-lock.yaml"])
            }
        }
    }

    /// Whether this scenario requires `enableGlobalVirtualStore: true`
    /// in the workspace manifest, and a pre-warm pass that primes the
    /// store before hyperfine's warmup runs.
    pub fn enables_gvs(self) -> bool {
        matches!(self, BenchmarkScenario::GvsFreshRestoreHotCacheHotStore)
    }

    /// Whether to populate `node_modules` with the measured install command
    /// before timing, including when `--warmup 0` is requested. Scenarios with
    /// [`Self::prewarm_install_args`] use their separate script instead.
    pub fn prewarms_node_modules(self) -> bool {
        matches!(
            self,
            BenchmarkScenario::IsolatedRepeatInstallHotCacheHotStore
                | BenchmarkScenario::IsolatedRepeatInstallColdCacheHotStore,
        )
    }

    /// Scenarios where pnpr's server-side resolution is expected to beat
    /// or match a direct pacquet install. Hot-cache fresh scenarios
    /// deliberately skip this canary because there is little resolution
    /// work left to offload and the remote pnpr hop can dominate. The
    /// repeat-install scenarios are the opposite: nothing may be
    /// offloaded at all, so a configured pnpr server must cost nothing
    /// ([pnpm/pnpm#13904](https://github.com/pnpm/pnpm/issues/13904)).
    pub fn expects_pnpr_not_slower_than_direct(self) -> bool {
        matches!(
            self,
            BenchmarkScenario::IsolatedFreshInstallColdCacheColdStore
                | BenchmarkScenario::IsolatedFreshInstallColdCacheHotStore
                | BenchmarkScenario::IsolatedRepeatInstallHotCacheHotStore
                | BenchmarkScenario::IsolatedRepeatInstallColdCacheHotStore,
        )
    }

    /// Which pnpr-side cache this scenario empties before every iteration.
    pub fn cold_pnpr_cache(self) -> Option<ColdPnprCache> {
        match self {
            BenchmarkScenario::IsolatedFreshRestoreColdCacheColdStoreColdPnpr => {
                Some(ColdPnprCache::Tarballs)
            }
            BenchmarkScenario::IsolatedFreshInstallColdCacheHotStoreColdPnprResolve => {
                Some(ColdPnprCache::Resolution)
            }
            _ => None,
        }
    }

    /// Whether to use the generated shared-subgraph fixture that guards
    /// peer-heavy resolution.
    pub fn uses_peer_heavy_fixture(self) -> bool {
        matches!(self, BenchmarkScenario::IsolatedPeerHeavyResolveHotCacheOffline)
    }

    /// Whether to use the generated `workspace:*` fixture that guards the
    /// install's walk over linked workspace packages.
    pub fn uses_linked_workspace_fixture(self) -> bool {
        matches!(self, BenchmarkScenario::IsolatedLinkedWorkspaceResolveHotCacheOffline)
    }

    /// Whether to use the generated multi-project fixture whose importers all
    /// resolve one heavy registry packument, the shape that reproduces the
    /// per-importer packument re-serialization of pnpm/pnpm#13077.
    pub fn uses_workspace_heavy_fixture(self) -> bool {
        matches!(self, BenchmarkScenario::IsolatedWorkspaceHeavyResolveHotCacheOffline)
    }

    /// Whether the scenario brings its own generated fixture rather than the
    /// static `package.json` / `pnpm-lock.yaml` pair. Such a fixture needs no
    /// pass to populate the npm proxy cache, since it names none of the
    /// packages the static lockfile does.
    pub fn uses_generated_fixture(self) -> bool {
        self.uses_peer_heavy_fixture()
            || self.uses_linked_workspace_fixture()
            || self.uses_workspace_heavy_fixture()
            || self.uses_injected_workspace_fixture()
            || self.uses_cargo_workspace_fixture()
    }

    pub fn uses_injected_workspace_fixture(self) -> bool {
        matches!(self, BenchmarkScenario::IsolatedInjectedWorkspaceRepeatInstallHotCacheHotStore)
    }

    pub fn uses_cargo_workspace_fixture(self) -> bool {
        matches!(self, BenchmarkScenario::CargoRepeatInstallHotCacheHotStore)
    }

    /// Whether the install fetches into the store and links nothing
    /// (`enableModulesDir: false`), reading a per-file store index.
    pub fn store_only(self) -> bool {
        matches!(self, BenchmarkScenario::StoreOnlyUnlockedDepsColdCacheHotStore)
    }

    /// Whether the seeded lockfile leaves the direct dependencies with
    /// peers out of its importer, so the install resolves those afresh,
    /// and whether the lockfile is trusted so that only the resolution
    /// reads metadata.
    pub fn unlocks_direct_deps(self) -> bool {
        matches!(self, BenchmarkScenario::StoreOnlyUnlockedDepsColdCacheHotStore)
    }

    /// Whether the measured command needs an online pre-warm followed by an
    /// offline, lockfile-only fresh resolve.
    fn is_offline_fresh_resolve(self) -> bool {
        matches!(
            self,
            BenchmarkScenario::IsolatedFreshResolveHotCacheOffline
                | BenchmarkScenario::IsolatedPeerHeavyResolveHotCacheOffline
                | BenchmarkScenario::IsolatedLinkedWorkspaceResolveHotCacheOffline
                | BenchmarkScenario::IsolatedWorkspaceHeavyResolveHotCacheOffline,
        )
    }
}
