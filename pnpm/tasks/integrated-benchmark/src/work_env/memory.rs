//! Peak-RSS measurement for the benchmarked installs.
//!
//! hyperfine reports time only, so peak memory is measured here, once per
//! target, with one untimed install under GNU `time -v`. Its
//! `Maximum resident set size` is the kernel's high-water mark for the
//! waited-for process tree (`RUSAGE_CHILDREN` propagates the maximum up the
//! wait chain), which is comparable across the TypeScript and Rust stacks
//! and is the quantity that OOMs, unlike per-language heap statistics,
//! which measure different allocators. The measure is record-only: no gate
//! reads it yet, because the noise profile of max-of-runs needs a baseline
//! first.

use super::{
    PnprResolverServer,
    WorkEnv,
    pnpr_restart::resolution_cold_servers,
};
use crate::cli_args::BenchmarkScenario;
use std::collections::HashMap;

// Only the Linux variant of `measure_peak_rss` spawns processes, so these
// imports exist only there; ungated they would be unused on other platforms.
#[cfg(target_os = "linux")]
use crate::verify::{
    self,
    executor,
};
#[cfg(target_os = "linux")]
use command_extra::CommandExtra;
#[cfg(target_os = "linux")]
use pipe_trait::Pipe;
#[cfg(target_os = "linux")]
use std::{
    fs,
    process::Command,
};

/// The file GNU `time -v` writes its report to inside a bench dir.
#[cfg(target_os = "linux")]
const PEAK_RSS_REPORT: &str = "PEAK_RSS.txt";

/// Peak RSS in bytes from GNU `time -v` output, or `None` when the report
/// has no such line.
#[cfg(any(target_os = "linux", test))]
pub(super) fn parse_peak_rss_bytes(time_output: &str) -> Option<u64> {
    // GNU time prefixes every report line with a tab.
    let line = time_output
        .lines()
        .map(str::trim_start)
        .find(|line| line.starts_with("Maximum resident set size (kbytes):"))?;
    let kbytes: u64 = line
        .trim_start_matches("Maximum resident set size (kbytes):")
        .trim()
        .parse()
        .ok()?;
    Some(kbytes * 1024)
}

impl WorkEnv {
    /// The `--measure-memory` pass: measure peak RSS, then merge it into the
    /// already-written diagnostics. Runs after `write_benchmark_diagnostics`
    /// because, like the traced runs, the measurement installs append their
    /// events to `BENCHMARK_OUTPUT.ndjson`, and only the timed runs' events
    /// may reach the phase summary.
    pub(super) fn run_peak_rss_measurement(
        &self,
        scenario: BenchmarkScenario,
        cleanup_command: &str,
        pnpr_servers: &mut [PnprResolverServer],
    ) {
        let peak_rss =
            self.measure_peak_rss(cleanup_command, resolution_cold_servers(scenario, pnpr_servers));
        self.record_peak_rss(&peak_rss);
        // The memory runs' cleanup removed the lockfiles the parity check
        // reads, so write them again, as after the traced runs.
        if scenario.uses_peer_heavy_fixture() {
            self.install_for_lockfile_comparison(cleanup_command);
        }
    }

    /// One untimed install per benchmarked target under GNU `time -v`,
    /// starting from the same per-iteration state a timed run starts from
    /// (the cleanup runs first). Returns peak RSS in bytes per bench id.
    /// `cold_servers` holds the pnpr servers a cold-cache scenario restarts
    /// with an empty cache before their target's run, as in
    /// [`Self::run_timed_iterations`].
    #[cfg(target_os = "linux")]
    pub(super) fn measure_peak_rss(
        &self,
        cleanup_command: &str,
        cold_servers: &mut [PnprResolverServer],
    ) -> HashMap<String, u64> {
        let time = verify::ensure_program("time");
        let time_program = time.get_program().to_os_string();
        let mut peak_rss = HashMap::new();
        let mut cold_servers = cold_servers.iter_mut();
        for id in self.benchmarked_ids() {
            if id.is_pnpr()
                && let Some(server) = cold_servers.next()
            {
                self.restart_pnpr_server_with_empty_cache(server);
            }
            Command::new("bash")
                .with_current_dir(self.root())
                .with_arg("-c")
                .with_arg(cleanup_command)
                .pipe_mut(executor("peak RSS cleanup"));
            let report_path = self.bench_dir(id).join(PEAK_RSS_REPORT);
            eprintln!("Measuring peak RSS for {id}...");
            Command::new(&time_program)
                .with_arg("-v")
                .with_arg("-o")
                .with_arg(&report_path)
                .with_arg("bash")
                .with_arg(self.script_path(id))
                .pipe_mut(executor("peak RSS install"));
            let output = fs::read_to_string(&report_path)
                .unwrap_or_else(|error| panic!("read {}: {error}", report_path.display()));
            let bytes = parse_peak_rss_bytes(&output)
                .unwrap_or_else(|| {
                    panic!(
                        "GNU time -v report at {} has no Maximum resident set size line",
                        report_path.display(),
                    )
                });
            peak_rss.insert(id.to_string(), bytes);
        }
        peak_rss
    }

    /// The benchmarks run on Linux, where GNU `time -v` exists; elsewhere
    /// there is nothing to measure with, so no memory data is recorded.
    #[cfg(not(target_os = "linux"))]
    pub(super) fn measure_peak_rss(
        &self,
        cleanup_command: &str,
        cold_servers: &mut [PnprResolverServer],
    ) -> HashMap<String, u64> {
        let _ = (self, cleanup_command, cold_servers);
        eprintln!("Peak-RSS measurement needs GNU time -v (Linux); recording no memory data");
        HashMap::new()
    }
}

#[cfg(test)]
mod tests;
