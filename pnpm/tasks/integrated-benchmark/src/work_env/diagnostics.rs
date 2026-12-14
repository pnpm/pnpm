use super::{
    BENCHMARK_DIAGNOSTICS_JSON,
    BENCHMARK_DIAGNOSTICS_MD,
    BENCHMARK_OUTPUT_LOG,
    BENCHMARK_REPORT_JSON,
    BenchmarkCommand,
    BenchmarkDiagnostics,
    BenchmarkTargetDiagnostics,
    PNPR_DIRECT_ABS_SLACK_SECONDS,
    PNPR_DIRECT_RATIO_MAX,
    WorkEnv,
    check_peer_heavy_speedup,
    collect_pnpr_direct_ratios,
    non_trivial_cold_batch,
    pnpr_cache_dir,
    read_benchmark_diagnostics,
    read_benchmark_report,
    read_phase_events,
    render_diagnostics_markdown,
    requires_fresh_pnpr_cold_batch_metrics,
    summarize_phase_events,
};
use crate::cli_args::{
    BenchmarkScenario,
    TargetKind,
};
use std::{
    collections::HashMap,
    fs,
    path::Path,
};

impl WorkEnv {
    /// Fail the run if a `pnpr@<rev>` target never actually went through its
    /// pnpr server. pnpr creates `resolver-cache` in its cache directory on
    /// the first resolve request and writes nothing else there before one,
    /// so a missing `resolver-cache` after the benchmark means the client
    /// resolved *directly* instead, the silent failure mode where a misnamed
    /// `PNPM_CONFIG_PNPR_SERVER` made every `pnpr@<rev>` row a duplicate of
    /// its `pacquet@<rev>` row. The rest of `pnpr-storage` (the layout file
    /// and the database) is written at startup, so it proves nothing. Better
    /// to abort than to publish meaningless pnpr-vs-direct numbers.
    pub(super) fn verify_pnpr_targets_were_routed(&self) {
        for id in self.target_ids().filter(|id| id.is_pnpr()) {
            let resolver_cache =
                pnpr_cache_dir(&self.bench_dir(id).join("pnpr-storage")).join("resolver-cache");
            assert!(
                resolver_cache.is_dir(),
                "pnpr server has no resolver cache at {resolver_cache:?} after the benchmark, \
                 `{id}` never routed through pnpr (it resolved directly), so its rows would \
                 silently duplicate the `pacquet@<rev>` install. Check that `.pnpr-env` exports \
                 `PNPM_CONFIG_PNPR_SERVER` and that the client reads it.",
            );
        }
    }
    pub(super) fn write_benchmark_diagnostics(&self) {
        let diagnostics = self.collect_benchmark_diagnostics();
        self.write_benchmark_diagnostics_files(&diagnostics);
    }
    /// Merge the untimed peak-RSS runs' results into the already-written
    /// diagnostics files. Runs after [`Self::write_benchmark_diagnostics`] so
    /// the measurement installs' trace events cannot reach the phase summary.
    pub(super) fn record_peak_rss(&self, peak_rss: &HashMap<String, u64>) {
        let path = self.root().join(BENCHMARK_DIAGNOSTICS_JSON);
        let mut diagnostics = read_benchmark_diagnostics(&path);
        for target in &mut diagnostics.targets {
            target.peak_rss_bytes = peak_rss.get(&target.id).copied();
        }
        self.write_benchmark_diagnostics_files(&diagnostics);
    }
    fn write_benchmark_diagnostics_files(&self, diagnostics: &BenchmarkDiagnostics) {
        let json = serde_json::to_string_pretty(diagnostics).expect("serialize diagnostics JSON");
        fs::write(self.root().join(BENCHMARK_DIAGNOSTICS_JSON), json)
            .expect("write benchmark diagnostics JSON");
        let markdown = render_diagnostics_markdown(diagnostics, self.options.selection.scenario);
        fs::write(self.root().join(BENCHMARK_DIAGNOSTICS_MD), &markdown)
            .expect("write benchmark diagnostics markdown");
    }
    pub(super) fn collect_benchmark_diagnostics(&self) -> BenchmarkDiagnostics {
        let report = read_benchmark_report(&self.root().join(BENCHMARK_REPORT_JSON));
        let commands_by_name: HashMap<String, BenchmarkCommand> = report.results
            .into_iter()
            .map(|command| (command.command.clone(), command))
            .collect();
        let targets = self
            .benchmarked_ids()
            .map(|id| {
                let id = id.to_string();
                let phase_events = read_phase_events(
                    &self
                        .root()
                        .join(&id)
                        .join(BENCHMARK_OUTPUT_LOG),
                );
                let command = commands_by_name.get(&id);
                BenchmarkTargetDiagnostics {
                    id,
                    hyperfine_mean_seconds: command.map(|command| {
                        command.wall_clock.mean
                    }),
                    hyperfine_min_seconds: command.map(|command| {
                        command.wall_clock.min
                    }),
                    peak_rss_bytes: None,
                    phase_summary: summarize_phase_events(&phase_events),
                    phase_events,
                }
            })
            .collect();

        BenchmarkDiagnostics {
            targets,
            pnpr_direct_ratios: collect_pnpr_direct_ratios(&commands_by_name),
        }
    }
    pub(super) fn verify_benchmark_diagnostics(&self) {
        let diagnostics = read_benchmark_diagnostics(&self.root().join(BENCHMARK_DIAGNOSTICS_JSON));
        self.verify_peer_heavy_lockfiles();
        self.verify_fresh_pnpr_cold_batch(&diagnostics);
        self.verify_pnpr_direct_ratios(&diagnostics);
        self.verify_peer_heavy_pacquet_pnpm_ratio(&diagnostics);
    }
    pub(super) fn verify_peer_heavy_lockfiles(&self) {
        if self.options.selection.scenario
            != Some(BenchmarkScenario::IsolatedPeerHeavyResolveHotCacheOffline)
        {
            return;
        }
        let mut lockfiles = self
            .target_ids()
            .map(|id| {
                let id_str = id.to_string();
                let path = self.bench_dir(id).join("pnpm-lock.yaml");
                let contents = fs::read_to_string(&path)
                    .unwrap_or_else(|error| panic!("read {path:?} for {id}: {error}"));
                let parsed = normalize_peer_heavy_lockfile(&contents, &path, &id_str);
                (id_str, parsed)
            });
        let (reference_id, reference) =
            lockfiles.next().expect("peer-heavy benchmark has at least one target");
        for (target_id, lockfile) in lockfiles {
            assert!(
                lockfile == reference,
                "peer-heavy lockfile from {target_id} differs from {reference_id}",
            );
        }
    }
    pub(super) fn verify_fresh_pnpr_cold_batch(&self, diagnostics: &BenchmarkDiagnostics) {
        if self.options.selection.scenario
            != Some(BenchmarkScenario::IsolatedFreshInstallColdCacheColdStore)
        {
            return;
        }
        for target in diagnostics.targets
            .iter()
            .filter(|target| requires_fresh_pnpr_cold_batch_metrics(&target.id))
        {
            let Some(partition) = target.phase_summary.partition.as_ref() else {
                panic!(
                    "{id} did not emit create_virtual_store_partition metrics; \
                     benchmark cannot prove the pnpr fresh install exercised the cold batch",
                    id = target.id,
                );
            };
            assert!(
                non_trivial_cold_batch(partition.cold, partition.total),
                "{id} did not exercise a non-trivial cold batch: warm={} cold={} skipped={} total={}",
                partition.warm,
                partition.cold,
                partition.skipped,
                partition.total,
                id = target.id,
            );
        }
    }
    pub(super) fn verify_pnpr_direct_ratios(&self, diagnostics: &BenchmarkDiagnostics) {
        let Some(scenario) = self.options.selection.scenario else { return };
        if !scenario.expects_pnpr_not_slower_than_direct() {
            return;
        }
        for ratio in &diagnostics.pnpr_direct_ratios {
            if ratio.revision != "HEAD" {
                continue;
            }
            assert!(
                ratio.ratio <= PNPR_DIRECT_RATIO_MAX
                    || ratio.pnpr_mean_seconds - ratio.pacquet_mean_seconds
                        <= PNPR_DIRECT_ABS_SLACK_SECONDS,
                "pnpr@{} was slower than pacquet@{}: ratio {:.3} > {:.3} (pnpr {:.3}s, pacquet {:.3}s)",
                ratio.revision,
                ratio.revision,
                ratio.ratio,
                PNPR_DIRECT_RATIO_MAX,
                ratio.pnpr_mean_seconds,
                ratio.pacquet_mean_seconds,
            );
        }
    }
    pub(super) fn verify_peer_heavy_pacquet_pnpm_ratio(&self, diagnostics: &BenchmarkDiagnostics) {
        if self.options.selection.scenario
            != Some(BenchmarkScenario::IsolatedPeerHeavyResolveHotCacheOffline)
            || !self.options.selection.targets
                .iter()
                .any(|target| target.kind == TargetKind::Pnpm && target.rev == "HEAD")
            || !self.options.selection.targets
                .iter()
                .any(|target| target.kind == TargetKind::Pacquet && target.rev == "HEAD")
        {
            return;
        }
        if let Err(message) = check_peer_heavy_speedup(diagnostics) {
            panic!("{message}");
        }
    }
}

/// Normalize format-specific lockfile header and package specifier fields so
/// `v9` (`pacquet@main`) and `v13` (`pacquet@HEAD`) lockfiles compare on their
/// resolved graph.
fn normalize_peer_heavy_lockfile(contents: &str, path: &Path, id: &str) -> pnpm_lockfile::Lockfile {
    let mut lockfile = pnpm_lockfile::Lockfile::parse(contents, path)
        .unwrap_or_else(|error| panic!("parse {path:?} for {id}: {error}"))
        .unwrap_or_else(|| panic!("empty {path:?} for {id}"));
    lockfile.lockfile_version = pnpm_lockfile::LockfileFormat::V9.version();
    if let Some(settings) = &mut lockfile.settings {
        settings.resolution = pnpm_lockfile::ResolutionSettings::default();
    }
    for package in lockfile.packages.iter_mut().flat_map(|packages| packages.values_mut()) {
        package.specifiers = None;
    }
    lockfile
}
