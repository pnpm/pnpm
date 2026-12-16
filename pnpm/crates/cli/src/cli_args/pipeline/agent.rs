//! The pull-based watch agent: poll a git repository for new revisions of
//! a branch, materialize each one into a persistent checkout, and run the
//! pipeline against it in a child process.
//!
//! This is the smallest thing that is actually CI, no leasing, no
//! webhook ingress, no coordinator: one daemon, one repository, one
//! branch. Execution deliberately happens in a spawned `pnpm pipeline`
//! process rather than in this one: the agent is the component that runs
//! arbitrary workspace code. The child inherits the agent's permissions;
//! process separation is not a sandbox.

use crate::process::Command;
use pnpm_crypto_hash::create_short_hash;
use pnpm_fs::LockMode;
use std::{
    fs,
    path::{
        Path,
        PathBuf,
    },
    time::Duration,
};

pub struct WatchInvocation {
    pub pipeline_name: Option<String>,
    pub no_cache: bool,
    pub report: bool,
    pub report_to: Option<String>,
    /// Forwarded to the child so a build can authenticate its reporting
    /// (and its installs) from an explicit auth file.
    pub npmrc_auth_file: Option<PathBuf>,
    pub polling: WatchPolling,
}

pub(crate) struct WatchPolling {
    /// The repository to poll, a URL or a local path, anything `git`
    /// accepts as a remote.
    pub repo: String,
    pub branch: String,
    pub interval: Duration,
    /// Poll once, build if there is a new revision, and exit.
    pub once: bool,
}

/// Where the agent keeps its state for one `(repo, branch)`: the
/// persistent checkout builds run in, and the last revision it built.
struct AgentDirs {
    checkout: PathBuf,
    head_file: PathBuf,
}

pub fn run_watch(invocation: &WatchInvocation, state_dir: &Path) -> miette::Result<()> {
    if invocation.polling.interval.is_zero() {
        return Err(miette::miette!("watch interval must be at least one second"));
    }
    let agent_dir = state_dir
        .join("pipeline")
        .join("agent")
        .join(create_short_hash(&format!(
            "{}\0{}",
            invocation.polling.repo, invocation.polling.branch,
        )));
    fs::create_dir_all(&agent_dir)
        .map_err(|error| miette::miette!("creating the agent directory: {error}"))?;
    let agent_display = agent_dir.display();
    let _lock = lock_agent(&agent_dir)
        .map_err(|error| miette::miette!("locking watch agent {agent_display}: {error}"))?;
    // Named after the repository so everything derived from the checkout
    // path (the run record's workspace identity above all) reads as the
    // project, not as "checkout".
    let dirs = AgentDirs {
        checkout: agent_dir
            .join("checkout")
            .join(repo_basename(&invocation.polling.repo)),
        head_file: agent_dir.join("head"),
    };
    pnpm_diagnostics::println!(
        "Watching {} ({}) every {}s; checkout: {}",
        invocation.polling.repo,
        invocation.polling.branch,
        invocation.polling.interval.as_secs(),
        dirs.checkout.display(),
    );
    if pnpm_diagnostics::stdout::reader_closed() {
        return Ok(());
    }
    watch_revisions(invocation, &dirs)
}

fn watch_revisions(invocation: &WatchInvocation, dirs: &AgentDirs) -> miette::Result<()> {
    loop {
        let result = poll_and_build(invocation, dirs);
        match result {
            Ok(Some(revision)) => pnpm_diagnostics::println!("Built {revision}."),
            Ok(None) => pnpm_diagnostics::println!("{} is up to date.", invocation.polling.branch),
            // A failed poll (the remote is briefly unreachable, a fetch
            // hiccup) must not kill a daemon; the next tick retries.
            Err(error) if invocation.polling.once => return Err(error),
            Err(error) => pnpm_diagnostics::eprintln!("[WARN] poll failed: {error}"),
        }
        // A daemon whose log reader left, as in `pnpm pipeline --watch | head -1`,
        // stops the way a SIGPIPE would stop it.
        if invocation.polling.once || pnpm_diagnostics::stdout::reader_closed() {
            return Ok(());
        }
        std::thread::sleep(invocation.polling.interval);
    }
}

/// One tick: compare the remote head with the last revision built, and
/// build it if they differ. Returns the revision built, or `None` when
/// there was nothing new.
fn poll_and_build(
    invocation: &WatchInvocation,
    dirs: &AgentDirs,
) -> miette::Result<Option<String>> {
    let head = remote_head(&invocation.polling.repo, &invocation.polling.branch)?;
    let last_built = fs::read_to_string(&dirs.head_file).ok();
    if last_built.as_deref().map(str::trim) == Some(head.as_str()) {
        return Ok(None);
    }
    materialize(invocation, dirs, &head)?;
    pnpm_diagnostics::println!("New revision {head}; running the pipeline…");
    run_pipeline_in_checkout(invocation, dirs, &head, last_built.as_deref())?;
    pnpm_fs::write_atomic(&dirs.head_file, head.as_bytes())
        .map_err(|error| miette::miette!("recording the built revision: {error}"))?;
    Ok(Some(head))
}

/// The repository's short name: the last path segment, minus a `.git`
/// suffix, reduced to the identifier alphabet. Falls back to "checkout"
/// for a remote it cannot name.
fn repo_basename(repo: &str) -> String {
    // A backslash ends a segment of a Windows path and is an ordinary
    // character in a POSIX file name, so only Windows may split on one.
    let trailing: &[char] = if cfg!(windows) { &['/', '\\'] } else { &['/'] };
    let separators: &[char] = if cfg!(windows) { &['/', '\\', ':'] } else { &['/', ':'] };
    let tail = repo
        .trim_end_matches(trailing)
        .rsplit(separators)
        .next()
        .unwrap_or_default()
        .trim_end_matches(".git");
    let name: String = tail
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
        .take(50)
        .collect();
    let name = name.trim_start_matches('.').to_string();
    if name.is_empty() { "checkout".to_string() } else { name }
}

fn remote_head(repo: &str, branch: &str) -> miette::Result<String> {
    let output = Command::new("git")
        .args(["ls-remote", "--", repo, &format!("refs/heads/{branch}")])
        .output()
        .map_err(|error| miette::miette!("running git ls-remote: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = stderr.trim();
        return Err(miette::miette!("git ls-remote {repo} failed: {stderr}"));
    }
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .next()
        .map(str::to_string)
        .ok_or_else(|| miette::miette!("branch {branch} does not exist in {repo}"))
}

/// Clone on first contact, fetch afterwards, and pin the working tree to
/// exactly `revision`. The checkout is persistent on purpose: gitignored
/// build outputs and `node_modules` survive between builds, so cache
/// restores and repeat installs stay warm.
fn materialize(
    invocation: &WatchInvocation,
    dirs: &AgentDirs,
    revision: &str,
) -> miette::Result<()> {
    if dirs.checkout.join(".git").exists() {
        git_ok_in(&dirs.checkout, &["fetch", "origin", &invocation.polling.branch])?;
    } else {
        git_ok(&[
            "clone",
            "--branch",
            &invocation.polling.branch,
            "--",
            &invocation.polling.repo,
            &dirs.checkout.to_string_lossy(),
        ])?;
    }
    git_ok_in(&dirs.checkout, &["reset", "--hard", "HEAD"])?;
    git_ok_in(&dirs.checkout, &["clean", "-fd"])?;
    git_ok_in(&dirs.checkout, &["checkout", "--force", "--detach", revision])
}

fn git_ok_in(cwd: &Path, args: &[&str]) -> miette::Result<()> {
    let mut command = Command::new("git");
    command.current_dir(cwd);
    run_git(command, args)
}

fn git_ok(args: &[&str]) -> miette::Result<()> {
    run_git(Command::new("git"), args)
}

fn run_git(mut command: Command, args: &[&str]) -> miette::Result<()> {
    let output = command
        .args(args)
        .output()
        .map_err(|error| miette::miette!("running git {args:?}: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stderr = stderr.trim();
    Err(miette::miette!("git {args:?} failed: {stderr}"))
}

/// Run `pnpm pipeline` against the checkout as a child process. The base
/// for affected selection is the previously built revision ("what
/// changed since the last build" is the agent's native question) with
/// the first build of a checkout running the full graph. Unsuccessful
/// children leave the revision pending for the next poll.
fn run_pipeline_in_checkout(
    invocation: &WatchInvocation,
    dirs: &AgentDirs,
    revision: &str,
    last_built: Option<&str>,
) -> miette::Result<()> {
    let program = pnpm_executor::current_pnpm_exe()
        .map_err(|error| miette::miette!("cannot locate the pnpm executable: {error}"))?;
    let mut child = Command::new(program);
    child.arg("pipeline");
    if let Some(name) = &invocation.pipeline_name {
        child.arg(name);
    }
    child.arg("--dir").arg(&dirs.checkout);
    match last_built {
        Some(last_built) => {
            child.arg("--base").arg(last_built.trim());
        }
        None => {
            child.arg("--full");
        }
    }
    if invocation.no_cache {
        child.arg("--no-cache");
    }
    if invocation.report {
        child.arg("--report");
    }
    if let Some(report_to) = &invocation.report_to {
        child.arg("--report-to").arg(report_to);
    }
    if let Some(auth_file) = &invocation.npmrc_auth_file {
        child.arg("--npmrc-auth-file").arg(auth_file);
    }
    match child.status() {
        Ok(status) if status.success() => {}
        Ok(status) => {
            return Err(miette::miette!(
                "pipeline for {revision} failed with {status}; the revision will be retried"
            ));
        }
        Err(error) => {
            return Err(miette::miette!("failed to run the pipeline for {revision}: {error}"));
        }
    }
    Ok(())
}

fn lock_agent(directory: &Path) -> std::io::Result<fs::File> {
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("lock"))?;
    pnpm_fs::try_lock_file(&file, LockMode::Exclusive).map_err(std::io::Error::other)?;
    Ok(file)
}

#[cfg(test)]
mod tests;
