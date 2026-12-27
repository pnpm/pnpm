use super::is_git_branch_lockfile_name;

#[test]
fn the_branch_file_matcher_requires_literal_dots_and_a_branch_segment() {
    for name in ["pnpm-lock.main.yaml", "pnpm-lock.feature.x.yaml"] {
        assert!(is_git_branch_lockfile_name(name), "{name} is a branch lockfile");
    }
    for name in
        ["pnpm-lock.yaml", "pnpm-lock..yaml", "pnpm-lock-main-yaml", "my-pnpm-lock.main.yaml"]
    {
        assert!(!is_git_branch_lockfile_name(name), "{name} is not a branch lockfile");
    }
}
