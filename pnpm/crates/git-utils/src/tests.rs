#![allow(
    clippy::disallowed_methods,
    reason = "test setup starts processes the executor does not run"
)]
use super::{
    CommandOutput,
    RunCommand,
    get_branches_containing_head,
    get_current_branch,
    get_head_commit,
    is_full_commit_hash,
    is_head_detached,
};
#[cfg(unix)]
use command_extra::CommandExtra;
use std::{
    fs,
    io,
    path::Path,
};
use tempfile::TempDir;

// The real provider is only reached by the FIFO tests, which need a
// filesystem object Windows has no equivalent of.
#[cfg(unix)]
use super::Host;

/// A provider whose subprocess spawn is a hard error, so a test that
/// reaches it fails instead of consulting the host's real repository.
struct NoGit;

impl RunCommand for NoGit {
    fn run(_: &str, _: &[&str], _: Option<&Path>) -> io::Result<CommandOutput> {
        unreachable!("the branch is readable from .git/HEAD without spawning git")
    }
}

/// A provider whose `git symbolic-ref` fails, which is what a repository
/// the `.git/HEAD` read declined to answer for looks like.
struct GitFails;

impl RunCommand for GitFails {
    fn run(_: &str, _: &[&str], _: Option<&Path>) -> io::Result<CommandOutput> {
        Ok(CommandOutput { success: false, stdout: String::new(), stderr: String::new() })
    }
}

fn repo_with_head(head: &str) -> TempDir {
    let dir = TempDir::new().unwrap();
    fs::create_dir(dir.path().join(".git")).unwrap();
    fs::write(dir.path().join(".git/HEAD"), head).unwrap();
    dir
}

#[test]
fn reads_the_branch_from_the_head_file() {
    let repo = repo_with_head("ref: refs/heads/feature/a-b\n");
    assert_eq!(get_current_branch::<NoGit>(repo.path()).as_deref(), Some("feature/a-b"));
}

#[test]
fn a_detached_head_has_no_branch() {
    let repo = repo_with_head("0123456789abcdef0123456789abcdef01234567\n");
    assert_eq!(get_current_branch::<NoGit>(repo.path()), None);
}

/// A linked worktree's `.git` is a file pointing at the real git dir;
/// the branch lives in the `HEAD` of the directory it names.
#[test]
fn follows_the_gitdir_indirection_of_a_worktree() {
    let dir = TempDir::new().unwrap();
    let git_dir = dir.path().join("real-git-dir");
    fs::create_dir(&git_dir).unwrap();
    fs::write(git_dir.join("HEAD"), "ref: refs/heads/linked\n").unwrap();
    let worktree = dir.path().join("worktree");
    fs::create_dir(&worktree).unwrap();
    fs::write(worktree.join(".git"), "gitdir: ../real-git-dir\n").unwrap();

    assert_eq!(get_current_branch::<NoGit>(&worktree).as_deref(), Some("linked"));
}

/// Without a readable `.git/HEAD` the answer comes from `git
/// symbolic-ref`, whose failure (not a repository) is `None`.
#[test]
fn falls_back_to_the_git_subprocess() {
    struct GitSaysMain;
    impl RunCommand for GitSaysMain {
        fn run(program: &str, args: &[&str], _: Option<&Path>) -> io::Result<CommandOutput> {
            assert_eq!(program, "git");
            assert_eq!(args, ["symbolic-ref", "--short", "HEAD"]);
            Ok(CommandOutput { success: true, stdout: "main\n".to_string(), stderr: String::new() })
        }
    }
    let dir = TempDir::new().unwrap();
    assert_eq!(get_current_branch::<GitSaysMain>(dir.path()).as_deref(), Some("main"));
    assert_eq!(get_current_branch::<GitFails>(dir.path()), None);
}

/// The repository is untrusted input, so `HEAD` is read only when it is a
/// plain file of a plausible size. Anything else falls back to `git
/// symbolic-ref` rather than being read.
#[test]
fn oversized_git_metadata_is_not_read() {
    let repo = repo_with_head(&"ref: refs/heads/main\n".repeat(1024));
    assert_eq!(get_current_branch::<GitFails>(repo.path()), None);

    let dir = TempDir::new().unwrap();
    let git_dir = dir.path().join("real-git-dir");
    fs::create_dir(&git_dir).unwrap();
    fs::write(git_dir.join("HEAD"), "ref: refs/heads/linked\n").unwrap();
    let worktree = dir.path().join("worktree");
    fs::create_dir(&worktree).unwrap();
    fs::write(worktree.join(".git"), format!("gitdir: {}\n", "x".repeat(9000))).unwrap();
    assert_eq!(get_current_branch::<GitFails>(&worktree), None);
}

/// A `HEAD` that is not a plain file (a symlink here, a FIFO or a device
/// in the cases this stands in for) is never opened, so a repository
/// cannot make the read block or balloon.
#[cfg(unix)]
#[test]
fn a_head_that_is_not_a_plain_file_is_not_read() {
    let dir = TempDir::new().unwrap();
    let target = dir.path().join("elsewhere");
    fs::write(&target, "ref: refs/heads/sneaky\n").unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir(&repo).unwrap();
    fs::create_dir(repo.join(".git")).unwrap();
    std::os::unix::fs::symlink(&target, repo.join(".git/HEAD")).unwrap();

    assert_eq!(get_current_branch::<GitFails>(&repo), None);
    assert!(!is_head_detached::<NoGit>(&repo), "refused metadata must not be queried by Git");
}

/// A FIFO at `HEAD` must be refused rather than opened: a plain `open`
/// on one blocks until a writer appears, which would hang every install
/// that consults the branch.
///
/// Refused metadata is a dead end rather than a reason to fall back, so
/// the real provider is used here: handing the same path to `git
/// symbolic-ref` would only move the same blocking read into the
/// subprocess. Both tests hang rather than fail if either guard is
/// dropped, which is the only way to observe an open that never returns.
#[cfg(unix)]
#[test]
fn a_head_that_is_a_fifo_does_not_block_the_read() {
    let repo = repo_with_fifo_head();

    assert_eq!(get_current_branch::<GitFails>(repo.path()), None);
    assert_eq!(get_current_branch::<Host>(repo.path()), None);
}

/// The `.git` pointer file of a worktree gets the same treatment: a FIFO
/// there is refused, and git is not asked to read it either.
#[cfg(unix)]
#[test]
fn a_gitdir_pointer_that_is_a_fifo_does_not_block_the_read() {
    let dir = TempDir::new().unwrap();
    let worktree = dir.path().join("worktree");
    fs::create_dir(&worktree).unwrap();
    make_fifo(&worktree.join(".git"));

    assert_eq!(get_current_branch::<Host>(&worktree), None);
}

#[cfg(unix)]
fn repo_with_fifo_head() -> TempDir {
    let repo = TempDir::new().unwrap();
    fs::create_dir(repo.path().join(".git")).unwrap();
    make_fifo(&repo.path().join(".git/HEAD"));
    repo
}

#[cfg(unix)]
fn make_fifo(path: &std::path::Path) {
    let status = std::process::Command::new("mkfifo")
        .with_arg(path)
        .status()
        .expect("run mkfifo");
    assert!(status.success(), "mkfifo failed");
}

#[test]
fn a_failed_head_verification_is_not_detached() {
    let repo = repo_with_head("0123456789abcdef0123456789abcdef01234567\n");
    assert!(
        !is_head_detached::<GitFails>(repo.path()),
        "a failed Git query must not confirm detachment",
    );
}

/// Providers answering `git for-each-ref` the way a detached HEAD's
/// repository would, failing every other invocation.
struct GitSaysFeatureAndMain;

impl RunCommand for GitSaysFeatureAndMain {
    fn run(program: &str, args: &[&str], _: Option<&Path>) -> io::Result<CommandOutput> {
        assert_eq!(program, "git");
        assert_eq!(
            args,
            [
                "for-each-ref",
                "refs/heads",
                "refs/remotes",
                "--contains",
                "HEAD",
                "--format=%(refname) %(symref)",
            ],
        );
        Ok(CommandOutput {
            success: true,
            stdout: [
                "refs/heads/main ",
                "refs/heads/feature ",
                "refs/remotes/origin/HEAD refs/remotes/origin/main",
                "refs/remotes/origin/main ",
                "refs/remotes/upstream/fix/login ",
                "",
            ]
            .join("\n"),
            stderr: String::new(),
        })
    }
}

struct GitSaysNothing;

impl RunCommand for GitSaysNothing {
    fn run(_: &str, _: &[&str], _: Option<&Path>) -> io::Result<CommandOutput> {
        Ok(CommandOutput { success: true, stdout: String::new(), stderr: String::new() })
    }
}

struct GitFailsForEachRef;

impl RunCommand for GitFailsForEachRef {
    fn run(_: &str, _: &[&str], _: Option<&Path>) -> io::Result<CommandOutput> {
        Ok(CommandOutput { success: false, stdout: String::new(), stderr: String::new() })
    }
}

#[test]
fn lists_the_local_and_remote_tracking_branches_containing_head_sorted() {
    assert_eq!(
        get_branches_containing_head::<GitSaysFeatureAndMain>(std::path::Path::new(".")),
        ["feature", "fix/login", "main"],
    );
}

#[test]
fn a_failed_branch_listing_is_empty() {
    assert!(
        get_branches_containing_head::<GitFailsForEachRef>(std::path::Path::new(".")).is_empty(),
    );
}

// A provider whose git spawn itself fails, which is what a machine
// without git looks like.
struct GitUnspawnable;

impl RunCommand for GitUnspawnable {
    fn run(_: &str, _: &[&str], _: Option<&Path>) -> io::Result<CommandOutput> {
        Err(io::Error::new(io::ErrorKind::NotFound, "no git"))
    }
}

#[test]
fn a_failing_git_spawn_yields_no_branches() {
    assert!(get_branches_containing_head::<GitUnspawnable>(std::path::Path::new(".")).is_empty());
}

#[test]
fn a_branch_listing_with_no_matches_is_empty() {
    assert!(get_branches_containing_head::<GitSaysNothing>(std::path::Path::new(".")).is_empty());
}

#[test]
fn a_full_commit_hash_is_a_sha1_or_sha256_object_name() {
    assert!(is_full_commit_hash("c9b30e71d704cd30fa71f2edd1ecc7dcc4985493"));
    assert!(is_full_commit_hash("C9B30E71D704CD30FA71F2EDD1ECC7DCC4985493"));
    assert!(is_full_commit_hash(
        "4158440b68fd5fbf48fb41c3f7b166c7fc09bf2cde032079d307855ca7be6987"
    ));
    assert!(is_full_commit_hash(
        "4158440B68FD5FBF48FB41C3F7B166C7FC09BF2CDE032079D307855CA7BE6987"
    ));
}

#[test]
fn a_full_commit_hash_rejects_abbreviated_padded_or_option_shaped_values() {
    for value in [
        "",
        "deadbeef",
        "--upload-pack=touch /tmp/pwned",
        "c9b30e71d704cd30fa71f2edd1ecc7dcc4985493 ",
        "c9b30e71d704cd30fa71f2edd1ecc7dcc498549z",
        "a".repeat(39).as_str(),
        "a".repeat(41).as_str(),
        "a".repeat(63).as_str(),
        "a".repeat(65).as_str(),
    ] {
        assert!(!is_full_commit_hash(value), "{value:?} must not pass");
    }
}

#[test]
fn get_head_commit_returns_full_sha_when_git_succeeds() {
    struct GitSaysHead;
    impl RunCommand for GitSaysHead {
        fn run(program: &str, args: &[&str], _: Option<&Path>) -> io::Result<CommandOutput> {
            assert_eq!(program, "git");
            assert_eq!(args, ["rev-parse", "--verify", "HEAD"]);
            Ok(CommandOutput {
                success: true,
                stdout: "c9b30e71d704cd30fa71f2edd1ecc7dcc4985493\n".to_owned(),
                stderr: String::new(),
            })
        }
    }

    assert_eq!(
        get_head_commit::<GitSaysHead>(Path::new(".")).as_deref(),
        Some("c9b30e71d704cd30fa71f2edd1ecc7dcc4985493"),
    );
}

#[test]
fn get_head_commit_returns_none_on_failure_or_invalid_sha() {
    struct GitSaysNotHash;
    impl RunCommand for GitSaysNotHash {
        fn run(_: &str, _: &[&str], _: Option<&Path>) -> io::Result<CommandOutput> {
            Ok(CommandOutput {
                success: true,
                stdout: "not-a-sha\n".to_owned(),
                stderr: String::new(),
            })
        }
    }

    let dir = Path::new(".");
    assert_eq!(get_head_commit::<GitFails>(dir), None);
    assert_eq!(get_head_commit::<GitUnspawnable>(dir), None);
    assert_eq!(get_head_commit::<GitSaysNotHash>(dir), None);
}
