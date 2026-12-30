/// Whether the file name matches `pnpm-lock.<branch>.yaml` with a non-empty branch.
#[must_use]
pub fn is_git_branch_lockfile_name(file_name: &str) -> bool {
    file_name
        .strip_prefix("pnpm-lock.")
        .and_then(|rest| rest.strip_suffix(".yaml"))
        .is_some_and(|branch| !branch.is_empty())
}

#[cfg(test)]
mod tests;
