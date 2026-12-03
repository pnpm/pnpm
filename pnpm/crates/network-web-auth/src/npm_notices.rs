use pnpm_reporter::Reporter;
use pnpm_text_sanitize::sanitize_inline;

use crate::global_log::global_info;

/// Print `notices`, the [`npm_notices`](pnpm_network::npm_notices) of a
/// response, in order. The text is registry-controlled, so control and
/// formatting characters are removed first, and a notice that is empty
/// afterwards is skipped.
pub fn report_npm_notices<Reporter: self::Reporter>(notices: &[String]) {
    for notice in notices {
        let sanitized = sanitize_inline(notice);
        if !sanitized.is_empty() {
            global_info::<Reporter>(sanitized.into_owned());
        }
    }
}
