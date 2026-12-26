#![allow(
    clippy::disallowed_methods,
    reason = "a test helper starts processes the executor does not run"
)]
//! Local git repositories for tests that install a git-hosted dependency.
//!
//! A test points its manifest at a repo on disk (`git+file://...`) rather
//! than a real forge, so the whole git install path (`ls-remote`
//! resolution, clone, `prepare`, packlist, link) runs without network
//! access. The TypeScript suite uses the same technique for its
//! `prepare`-script coverage (`createGitPreparePackage` in
//! `installing/deps-installer/test/install/lifecycleScripts.ts`).
//!
//! Repos that need a *host* identity (a `codeload.github.com` archive
//! URL, `gitHosted: true`) can't be modeled this way; those resolve to
//! a tarball and are covered at the resolver level instead.
use command_extra::CommandExtra;

use std::{
    fmt::Write as _,
    fs,
    io::{
        BufRead,
        BufReader,
        Write,
    },
    net::{
        SocketAddr,
        TcpListener,
        TcpStream,
    },
    path::{
        Component,
        Path,
        PathBuf,
    },
    process::Command,
    sync::{
        Arc,
        atomic::{
            AtomicBool,
            Ordering,
        },
    },
    thread,
    time::Duration,
};

use url::Url;

/// Loopback dumb-HTTP git server exposing a [`GitRepoFixture`]'s bare clone
/// over `git+http://127.0.0.1:<port>/<name>.git` for tests where a remote
/// registry manifest references a git repository.
pub struct ServedGitRepo {
    addr: SocketAddr,
    repo_name: String,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl ServedGitRepo {
    /// `http://127.0.0.1:<port>/<name>.git` URL of the bare repository.
    #[must_use]
    pub fn http_url(&self) -> String {
        format!("http://{}/{}", self.addr, self.repo_name)
    }

    /// `git+http://127.0.0.1:<port>/<name>.git#<committish>` specifier.
    #[must_use]
    pub fn git_url_at(&self, committish: &str) -> String {
        format!("git+{}#{committish}", self.http_url())
    }
}

impl Drop for ServedGitRepo {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(self.addr);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// A git work tree plus the bare clone a test's manifest points at.
///
/// Every [`Self::commit`] and [`Self::tag`] mirrors the work tree into
/// the bare repo, so the URL accessors always describe current history.
pub struct GitRepoFixture {
    work: PathBuf,
    bare: PathBuf,
}

impl GitRepoFixture {
    /// Create an empty repo under `root`, as a work tree at
    /// `<root>/<name>-src` and a bare clone at `<root>/<name>.git`.
    ///
    /// Put `root` outside the project being installed into, a git repo
    /// nested inside the workspace would be picked up as part of it.
    #[must_use]
    pub fn init(root: &Path, name: &str) -> Self {
        Self::init_with_options(root, name, &[])
    }

    /// [`Self::init`] in the SHA-1 object format, whatever the
    /// contributor's `init.defaultObjectFormat`.
    #[must_use]
    pub fn init_sha1(root: &Path, name: &str) -> Self {
        Self::init_with_options(root, name, &["--object-format=sha1"])
    }

    /// [`Self::init`] in the SHA-256 object format, whose commit hashes
    /// are 64 hexadecimal characters.
    #[must_use]
    pub fn init_sha256(root: &Path, name: &str) -> Self {
        Self::init_with_options(root, name, &["--object-format=sha256"])
    }

    fn init_with_options(root: &Path, name: &str, init_options: &[&str]) -> Self {
        let work = root.join(format!("{name}-src"));
        let bare = root.join(format!("{name}.git"));
        fs::create_dir_all(&work).expect("create git work tree");
        fs::create_dir_all(&bare).expect("create bare repo directory");

        let mut bare_init = vec!["init", "-q", "--bare", "-b", "main", "--template="];
        bare_init.extend_from_slice(init_options);
        git(&bare, &bare_init);
        override_global_config(&bare, &[]);
        let mut work_init = vec!["init", "-q", "-b", "main", "--template="];
        work_init.extend_from_slice(init_options);
        git(&work, &work_init);
        let bare_path = bare.to_string_lossy();
        // What `git remote add origin <bare>` would write.
        let origin = [
            (r#"remote "origin""#, "url", &*bare_path),
            (r#"remote "origin""#, "fetch", "+refs/heads/*:refs/remotes/origin/*"),
        ];
        override_global_config(&work.join(".git"), &[&IDENTITY[..], &origin].concat());

        Self { work, bare }
    }

    /// Write `contents` to `relative_path` in the work tree, creating
    /// parent directories. Not committed until [`Self::commit`] runs.
    pub fn write_file(&self, relative_path: &str, contents: &str) {
        let path = self.work.join(relative_path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create fixture parent directory");
        }
        fs::write(&path, contents).unwrap_or_else(|err| panic!("write {}: {err}", path.display()));
    }

    /// Create a symlink at `relative_path` pointing at `target`, which
    /// is interpreted relative to the link's own directory the way git
    /// records one. Not committed until [`Self::commit`] runs.
    ///
    /// Unix only: Windows needs a privilege ordinary test runs do not
    /// have, so a test that checks symlink handling gates on the target
    /// family rather than probing for one.
    #[cfg(unix)]
    pub fn write_symlink(&self, relative_path: &str, target: &str) {
        let path = self.work.join(relative_path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create fixture parent directory");
        }
        std::os::unix::fs::symlink(target, &path)
            .unwrap_or_else(|err| panic!("link {}: {err}", path.display()));
    }

    /// Stage every change, commit it, mirror to the bare repo, and
    /// return the new commit's SHA.
    #[must_use]
    pub fn commit(&self, message: &str) -> String {
        git(&self.work, &["add", "-A"]);
        git(&self.work, &["commit", "-q", "-m", message]);
        self.mirror();
        self.head()
    }

    /// Create an annotated tag on `HEAD` and mirror it to the bare repo.
    pub fn tag(&self, name: &str) {
        git(&self.work, &["tag", "-a", name, "-m", name]);
        self.mirror();
    }

    /// Force-push every branch and tag into the bare repo, so what a
    /// test resolves against always matches the work tree. The refspecs
    /// are spelled out because git will not combine `--all` with `--tags`.
    fn mirror(&self) {
        git(
            &self.work,
            &[
                "push",
                "-q",
                "--force",
                "origin",
                "refs/heads/*:refs/heads/*",
                "refs/tags/*:refs/tags/*",
            ],
        );
        git(&self.bare, &["update-server-info"]);
    }

    /// SHA of the work tree's current `HEAD`.
    #[must_use]
    pub fn head(&self) -> String {
        git(&self.work, &["rev-parse", "HEAD"]).trim().to_string()
    }

    /// Expose this bare clone over loopback HTTP (`git+http://127.0.0.1:<port>/...`)
    /// until the returned [`ServedGitRepo`] is dropped.
    #[must_use]
    pub fn serve_http(&self) -> ServedGitRepo {
        git(&self.bare, &["update-server-info"]);
        let root = self.bare
            .parent()
            .expect("bare repo has parent directory")
            .to_path_buf();
        let repo_name = self.bare
            .file_name()
            .expect("bare repo has file name")
            .to_string_lossy()
            .into_owned();
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback git http server");
        let addr = listener.local_addr().expect("read local addr");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if stop_flag.load(Ordering::Relaxed) {
                    break;
                }
                serve_git_http_request(&root, stream);
            }
        });
        ServedGitRepo { addr, repo_name, stop, handle: Some(handle) }
    }

    /// `file://` URL of the bare repo, the transport half of a git
    /// specifier, and the `repo` field a `type: git` resolution records.
    #[must_use]
    pub fn file_url(&self) -> String {
        // `dunce` keeps Windows paths in their `C:\...` form rather than
        // the `\\?\` UNC prefix, which `Url::from_file_path` would
        // otherwise carry into the URL and `git` would reject.
        let canonical = dunce::canonicalize(&self.bare).expect("canonicalize bare repo path");
        Url::from_file_path(&canonical)
            .unwrap_or_else(|()| panic!("build a file:// URL for {}", canonical.display()))
            .to_string()
    }

    /// The `git+file://...#<committish>` specifier a manifest declares to
    /// install this repo at `committish` (a SHA, tag, or branch).
    #[must_use]
    pub fn git_url_at(&self, committish: &str) -> String {
        format!("git+{}#{committish}", self.file_url())
    }
}

/// `git init` a repository at `path` on branch `main`, whatever the
/// contributor's `init.defaultBranch`, for a test that needs a repo
/// without the work tree and bare clone [`GitRepoFixture`] pairs up.
///
/// Overrides the user-global `core.excludesFile`, `core.attributesFile`,
/// `core.hooksPath`, `core.fsmonitor`, `core.autocrlf`, and `gpgsign`
/// settings and skips the user-global `init.templateDir`, so a
/// contributor's own git configuration cannot change what the repo
/// ignores, what it runs on staging and commit, what bytes a checkout
/// writes, or whether it demands a signing key. Configuration beyond
/// those still reaches it.
pub fn init_isolated_repo(path: &Path) {
    fs::create_dir_all(path).expect("create git repo directory");
    git(path, &["init", "-q", "-b", "main", "--template="]);
    override_global_config(&path.join(".git"), &IDENTITY);
}

/// The commit and tag author of every fixture repo.
const IDENTITY: [ConfigEntry<'static>; 2] =
    [("user", "email", "test@example.invalid"), ("user", "name", "Test")];

/// The path of every file in `repo` that git does not ignore, tracked or
/// not, as `git ls-files --cached --others --exclude-standard` lists them.
///
/// A test that asserts on pnpm's cache keys can check its own premise
/// with this: pnpm derives a task's inputs from the same listing, so a
/// fixture file missing here is a file the cache key cannot see.
#[must_use]
pub fn unignored_files(repo: &Path) -> Vec<String> {
    git(repo, &["ls-files", "--cached", "--others", "--exclude-standard"])
        .lines()
        .map(str::to_string)
        .collect()
}

/// A `(section, key, value)` line of a git config file. `section` carries a
/// subsection in quotes when it has one, as in `remote "origin"`.
type ConfigEntry<'a> = (&'a str, &'a str, &'a str);

/// Override, in the local configuration of the repo whose git directory is
/// `git_dir`, the user-global settings that would otherwise change what a
/// fixture repo does: `core.excludesFile`, `core.attributesFile`,
/// `core.hooksPath`, `core.fsmonitor`, `core.autocrlf`, and `gpgsign`, and
/// set the `extra` entries alongside them. Configuration this does not name
/// still reaches the repo.
///
/// The entries are appended to the config file directly rather than set
/// with one `git config` process each: fixtures are built per test, and a
/// process spawn is expensive on Windows.
///
/// `git ls-files --exclude-standard` consults the user-global excludes
/// file, and pnpm builds a task's cache inputs from that listing. A
/// contributor who ignores one of a fixture's file names globally would
/// otherwise watch the file drop out of the hashed inputs, and the test
/// asserting that editing it invalidates the task would fail on their
/// machine alone. Local configuration also covers the `git` that pnpm
/// itself spawns inside the repo, not just the fixture's own calls.
///
/// A bare repo needs this too: `git push` runs the receiving side's
/// `pre-receive` and `update` hooks from that repo's `core.hooksPath`.
///
/// The repo must have been created with `git init --template=`, since
/// a user-global `init.templateDir` would otherwise seed `info/exclude`,
/// which no configuration setting overrides.
fn override_global_config(git_dir: &Path, extra: &[ConfigEntry<'_>]) {
    // A path that does not exist: git reads a missing excludes or
    // attributes file as empty, and a missing hooks directory as no
    // hooks. `/dev/null` would not work on Windows.
    let absent = git_dir.join("absent-global-config");
    let absent = absent.to_string_lossy();
    let overrides = [
        ("core", "excludesFile", &*absent),
        // User-global attributes can assign a `clean` filter to a fixture's
        // files, a user-global `core.hooksPath` its own hooks, and a
        // user-global `core.fsmonitor` a command git consults whenever it
        // refreshes the index: each runs the contributor's arbitrary code on
        // `git add` and commit.
        ("core", "attributesFile", &*absent),
        ("core", "hooksPath", &*absent),
        ("core", "fsmonitor", "false"),
        // Git for Windows installs with `core.autocrlf = true`, which writes
        // CRLF into a checkout. A fixture's own files reach the work tree as
        // written, so a second work tree of the same repo would hold
        // different bytes and hash differently.
        ("core", "autocrlf", "false"),
        // Neutralise a user-global `gpgsign = true`, which would
        // otherwise demand a real signing key for every commit and tag.
        ("commit", "gpgsign", "false"),
        ("tag", "gpgsign", "false"),
    ];
    let mut config = String::new();
    for (section, key, value) in overrides.iter().chain(extra) {
        writeln!(config, "[{section}]\n\t{key} = {}", quote_config_value(value)).expect(
            "write to a String",
        );
    }
    let path = git_dir.join("config");
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .and_then(|mut file| file.write_all(config.as_bytes()))
        .unwrap_or_else(|err| panic!("append to {}: {err}", path.display()));
}

/// `value` as a quoted git config value, escaped as `git config` would write
/// it. Git reads a backslash as the start of an escape sequence, so a Windows
/// path written bare would lose its separators or fail to parse, and a raw
/// newline would end the value.
fn quote_config_value(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('"');
    for character in value.chars() {
        match character {
            '\\' | '"' => {
                quoted.push('\\');
                quoted.push(character);
            }
            '\n' => quoted.push_str(r"\n"),
            _ => quoted.push(character),
        }
    }
    quoted.push('"');
    quoted
}

/// Run `git` with `args` in `cwd` and return its stdout.
///
/// Panics when `git` is missing or the command fails, per
/// `pnpm/AGENTS.md`, a test must not tolerate an under-provisioned
/// environment by skipping.
fn git(cwd: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .with_args(args)
        .with_current_dir(cwd)
        .output()
        .unwrap_or_else(|err| panic!("run `git {}`: {err}", args.join(" ")));
    assert!(
        output.status.success(),
        "`git {}` failed in {}:\n{}",
        args.join(" "),
        cwd.display(),
        String::from_utf8_lossy(&output.stderr),
    );
    String::from_utf8(output.stdout).expect("git stdout is UTF-8")
}

fn serve_git_http_request(root: &Path, mut stream: TcpStream) {
    let io_timeout = Some(Duration::from_secs(5));
    let _ = stream.set_read_timeout(io_timeout);
    let _ = stream.set_write_timeout(io_timeout);
    let Some(rel) = read_http_request_rel_path(BufReader::new(&stream)) else {
        return;
    };
    if is_safe_relative_http_path(&rel)
        && let Ok(bytes) = fs::read(root.join(&rel))
    {
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            bytes.len(),
        );
        let _ = stream.write_all(&bytes);
    } else {
        let _ = write!(
            stream,
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
    }
}

fn read_http_request_rel_path(mut reader: BufReader<&TcpStream>) -> Option<String> {
    let mut request_line = String::new();
    let bytes_read = reader.read_line(&mut request_line).ok()?;
    if bytes_read == 0 || !request_line.ends_with('\n') {
        return None;
    }
    loop {
        let mut header = String::new();
        let hdr_bytes = reader.read_line(&mut header).ok()?;
        if hdr_bytes == 0 || !header.ends_with('\n') {
            return None;
        }
        if header.trim().is_empty() {
            break;
        }
    }
    let raw_target = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or("/");
    let rel = raw_target
        .split('?')
        .next()
        .unwrap_or("/")
        .trim_start_matches('/');
    Some(rel.to_string())
}

fn is_safe_relative_http_path(rel: &str) -> bool {
    !rel.is_empty()
        && !rel.contains('\\')
        && Path::new(rel)
            .components()
            .all(|comp| matches!(comp, Component::Normal(_)))
}

/// A forwarding Git wrapper that records acquisition and `ls-remote` commands
/// without changing process-global PATH. CLI tests prepend its directory only
/// on the child.
#[cfg(unix)]
pub struct GitCommandLog {
    pub bin: PathBuf,
    log: PathBuf,
    ls_remote_log: PathBuf,
}

#[cfg(unix)]
impl GitCommandLog {
    #[must_use]
    pub fn new(root: &Path) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let bin_dir = root.join("git-wrapper");
        fs::create_dir_all(&bin_dir).unwrap();
        let bin = bin_dir.join("git");
        let log = bin_dir.join("acquisitions.log");
        let ls_remote_log = bin_dir.join("ls-remote.log");
        let output = Command::new("sh")
            .with_args(["-c", "command -v git"])
            .output()
            .unwrap();
        assert!(output.status.success(), "locate git: {output:?}");
        let git = String::from_utf8(output.stdout).unwrap();
        fs::write(bin_dir.join("real-git"), git.trim()).unwrap();
        let script = r#"#!/bin/sh
wrapper_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
real_git=$(cat "$wrapper_dir/real-git")
case "$1" in
clone) printf '%s\n' "$4" >> "$wrapper_dir/acquisitions.log";;
fetch) printf '%s\n' "$PWD" >> "$wrapper_dir/acquisitions.log";;
ls-remote) printf '%s\n' "$*" >> "$wrapper_dir/ls-remote.log";;
esac
exec "$real_git" "$@"
"#;
        fs::write(&bin, script).unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(&log, "").unwrap();
        fs::write(&ls_remote_log, "").unwrap();
        Self { bin, log, ls_remote_log }
    }

    #[must_use]
    pub fn acquisitions(&self) -> Vec<PathBuf> {
        fs::read_to_string(&self.log)
            .unwrap()
            .lines()
            .map(PathBuf::from)
            .collect()
    }

    /// The arguments of every `git ls-remote` run, one line per run.
    #[must_use]
    pub fn ls_remote_calls(&self) -> Vec<String> {
        fs::read_to_string(&self.ls_remote_log)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect()
    }
}
