use super::{
    cache_environment,
    normalize_node_path,
};
use pnpm_config::Config;
#[cfg(windows)]
use std::path::Path;

#[test]
fn cache_environment_normalizes_workspace_node_path_across_worktrees() {
    let dir_a = tempfile::tempdir().expect("tempdir a");
    let dir_b = tempfile::tempdir().expect("tempdir b");
    let worktree_a = dir_a.path().join("wt-a");
    let worktree_b = dir_b.path().join("wt-b");
    std::fs::create_dir_all(&worktree_a).expect("create worktree a");
    std::fs::create_dir_all(&worktree_b).expect("create worktree b");
    let delimiter = if cfg!(windows) { ";" } else { ":" };
    let external =
        if cfg!(windows) { r"C:\shared-global\node_modules" } else { "/opt/shared/node_modules" };

    let mut config_a = Config::new();
    config_a.extra_env.insert(
        "NODE_PATH".to_string(),
        [
            worktree_a
                .join("node_modules/.pnpm/node_modules")
                .display()
                .to_string(),
            worktree_a.display().to_string(),
            external.to_string(),
        ]
        .join(delimiter),
    );
    let mut config_b = Config::new();
    config_b.extra_env.insert(
        "NODE_PATH".to_string(),
        [
            worktree_b
                .join("node_modules/.pnpm/node_modules")
                .display()
                .to_string(),
            worktree_b.display().to_string(),
            external.to_string(),
        ]
        .join(delimiter),
    );

    let env_a = cache_environment(&config_a, &worktree_a);
    let env_b = cache_environment(&config_b, &worktree_b);
    let expected = format!(
        "<workspace>/node_modules/.pnpm/node_modules{delimiter}<workspace>{delimiter}{external}",
    );
    assert_eq!(env_a.get("NODE_PATH").map(String::as_str), Some(expected.as_str()));
    assert_eq!(env_a.get("NODE_PATH"), env_b.get("NODE_PATH"));
}

#[test]
fn normalize_node_path_distinguishes_literal_workspace_tokens() {
    let dir = tempfile::tempdir().expect("tempdir");
    let workspace = dir.path();
    let delimiter = if cfg!(windows) { ";" } else { ":" };
    let normalized_real = normalize_node_path(
        &workspace
            .join("lib")
            .display()
            .to_string(),
        workspace,
    );
    let literal = ["<workspace>", "<workspace>/lib", "<literal><workspace>/lib"].join(delimiter);
    let normalized_literal = normalize_node_path(&literal, workspace);
    assert_eq!(normalized_real, "<workspace>/lib");
    assert_eq!(
        normalized_literal,
        ["<literal><workspace>", "<literal><workspace>/lib", "<literal><literal><workspace>/lib",]
            .join(delimiter),
    );
    assert_ne!(normalized_real, normalized_literal);

    let single_literal = normalize_node_path("<workspace>/lib", workspace);
    let two_entries = normalize_node_path(
        &[
            "<literal>",
            &workspace
                .join("lib")
                .display()
                .to_string(),
        ]
        .join(delimiter),
        workspace,
    );
    assert_ne!(single_literal, two_entries);
}

#[cfg(windows)]
#[test]
fn normalize_node_path_handles_windows_delimiters_and_separators() {
    let workspace = Path::new(r"C:\work\tree-one");
    let raw = r"C:\work\tree-one\packages\app\node_modules;C:\work\tree-one;D:\external\modules;<workspace>\lib";
    assert_eq!(
        normalize_node_path(raw, workspace),
        r"<workspace>/packages/app/node_modules;<workspace>;D:\external\modules;<literal><workspace>\lib",
    );
}
