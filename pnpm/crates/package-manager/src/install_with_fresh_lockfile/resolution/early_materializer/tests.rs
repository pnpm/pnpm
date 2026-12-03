use super::{
    EarlyMaterializationFit,
    early_materialization_eligible,
};
use pnpm_config::{
    Config,
    NodeLinker,
};

/// The default shape this optimization is built for: an isolated,
/// unfiltered, non-hoisted install with no custom fetcher.
fn eligible_fit(config: &Config) -> EarlyMaterializationFit<'_> {
    EarlyMaterializationFit {
        config,
        node_linker: NodeLinker::Isolated,
        lockfile_only: false,
        materializes_subset: false,
        is_hoisted: false,
        has_custom_fetcher: false,
    }
}

/// The global virtual store rules early materialization out on its own, so
/// a case that checks one other input starts from a project-local store.
fn project_local_config() -> Config {
    Config { enable_global_virtual_store: false, ..Config::default() }
}

/// Guards the platform assumption the rest of these cases rest on: where
/// the directory-clone cache serves slots, early materialization is off
/// regardless of the other inputs.
#[test]
fn the_baseline_fit_tracks_the_directory_clone_cache() {
    let config = project_local_config();
    assert_eq!(
        early_materialization_eligible(eligible_fit(&config)),
        !pnpm_deps_restorer::DirCloneCache::eligible(&config, NodeLinker::Isolated),
    );
    assert!(!early_materialization_eligible(eligible_fit(&Config::default())));
}

#[test]
fn force_rules_out_early_materialization() {
    let config = Config { force: true, ..project_local_config() };
    assert!(!early_materialization_eligible(eligible_fit(&config)));
}

#[test]
fn a_lockfile_only_run_rules_out_early_materialization() {
    let config = project_local_config();
    let fit = EarlyMaterializationFit { lockfile_only: true, ..eligible_fit(&config) };
    assert!(!early_materialization_eligible(fit));
}
