//! Peak-RSS measurement for the benchmarked installs.
//!
//! hyperfine reports time only, so peak memory is measured here, once per
//! target, with one untimed install under GNU `time -v`. Its
//! `Maximum resident set size` is the largest peak RSS of any single process
//! the install script waited for (`RUSAGE_CHILDREN` keeps the maximum, not
//! a sum), so it is the client's footprint: a pnpr server runs outside the
//! script and is not counted. That is comparable across the TypeScript and
//! Rust stacks and is the quantity that OOMs, unlike per-language heap
//! statistics, which measure different allocators. The measure is
//! record-only: no gate reads it yet, because the noise profile of
//! max-of-runs needs a baseline first.

use super::{
    WorkEnv,
    pnpr_restart::resolution_cold_servers,
    server_config::PnprResolverServer,
};
use crate::cli_args::BenchmarkScenario;
use std::collections::HashMap;

// Only the Linux variant of `measure_peak_rss` spawns processes, so these
// imports exist only there; ungated they would be unused on other platforms.
#[cfg(target_os = "linux")]
use super::BenchId;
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
    path::Path,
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

/// Append an `env` prefix to `command` that gives the measured install the
/// caller's `LC_ALL`, which the `LC_ALL=C` set for GNU `time` (so its report
/// labels are the English ones [`parse_peak_rss_bytes`] reads) would
/// otherwise override.
#[cfg(target_os = "linux")]
fn with_inherited_locale(command: Command) -> Command {
    let command = command.with_arg("env");
    match std::env::var_os("LC_ALL") {
        Some(locale) => command.with_arg({
            let mut assignment = std::ffi::OsString::from("LC_ALL=");
            assignment.push(locale);
            assignment
        }),
        None => command.with_arg("-u").with_arg("LC_ALL"),
    }
}

impl WorkEnv {
    /// The `--measure-memory` pass: measure peak RSS, then merge it into the
    /// diagnostics; see [`Self::record_peak_rss`] for why this runs after
    /// `write_benchmark_diagnostics`.
    pub(super) fn run_peak_rss_measurement(
        &self,
        scenario: BenchmarkScenario,
        cleanup_command: &str,
        pnpr_servers: &mut [PnprResolverServer],
    ) {
        let peak_rss =
            self.measure_peak_rss(cleanup_command, resolution_cold_servers(scenario, pnpr_servers));
        self.record_peak_rss(&peak_rss);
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
        let time_program = verify::gnu_time();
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
            eprintln!("Measuring peak RSS for {id}...");
            // Record-only: a failed probe leaves this target without a value
            // rather than discarding the timed results.
            match self.probe_peak_rss(time_program, id) {
                Ok(bytes) => {
                    peak_rss.insert(id.to_string(), bytes);
                }
                Err(error) => eprintln!("Peak RSS not recorded for {id}: {error}"),
            }
        }
        peak_rss
    }

    /// Run `id`'s install once under GNU `time -v` and read its peak RSS.
    #[cfg(target_os = "linux")]
    fn probe_peak_rss(&self, time_program: &Path, id: BenchId<'_>) -> Result<u64, String> {
        let report_path = self.bench_dir(id).join(PEAK_RSS_REPORT);
        let status = Command::new(time_program)
            .with_env("LC_ALL", "C")
            .with_arg("-v")
            .with_arg("-o")
            .with_arg(&report_path)
            .pipe(with_inherited_locale)
            .with_arg("bash")
            .with_arg(self.script_path(id))
            .status()
            .map_err(|error| format!("run {}: {error}", time_program.display()))?;
        if !status.success() {
            return Err(format!("the install exited with {status}"));
        }
        let output = fs::read_to_string(&report_path)
            .map_err(|error| format!("read {}: {error}", report_path.display()))?;
        parse_peak_rss_bytes(&output)
            .ok_or_else(|| {
                format!("{} has no Maximum resident set size line", report_path.display())
            })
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
