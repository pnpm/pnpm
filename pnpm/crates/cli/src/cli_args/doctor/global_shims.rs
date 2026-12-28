use super::CheckResult;
use crate::shim_dispatch::{
    native_shims,
    outdated_shims,
};
use std::{
    io,
    path::Path,
};

const TITLE: &str = "Global shims";

/// Report the project-aware global shims that do not run this pnpm. An
/// installer other than pnpm replaces pnpm without them.
pub(super) fn check_global_shims(global_bin: Option<&Path>) -> CheckResult {
    let Some(bin_dir) = global_bin else {
        return CheckResult::pass(TITLE.to_owned(), "none");
    };
    let result = pnpm_executor::current_executable()
        .and_then(|executable| compare_global_shims(&executable, bin_dir));
    result.unwrap_or_else(|error| {
        CheckResult::warn(
            TITLE.to_owned(),
            format!("could not read the shims in {}: {error}", bin_dir.display()),
            "Check the permissions of the global bin directory.",
        )
    })
}

pub(super) fn compare_global_shims(executable: &Path, bin_dir: &Path) -> io::Result<CheckResult> {
    let outdated = outdated_shims(executable, bin_dir)?;
    if !outdated.is_empty() {
        return Ok(CheckResult::warn(
            TITLE.to_owned(),
            format!("missing, broken, or running another pnpm: {}", outdated.join(", ")),
            r#"Run "pnpm shim repair" to make them run this pnpm."#,
        ));
    }
    let shims = native_shims(bin_dir)?;
    let detail = if shims.is_empty() { "none".to_owned() } else { shims.join(", ") };
    Ok(CheckResult::pass(TITLE.to_owned(), detail))
}
