#[derive(Clone, Copy)]
pub(super) enum LeadingSlash {
    Keep,
    Add,
}

/// Split slash runs, preserving Windows UNC roots as minimatch does.
pub(super) fn split_on_slash_runs_into<'a>(
    path: &'a str,
    leading: LeadingSlash,
    out: &mut Vec<&'a str>,
) {
    out.clear();
    if matches!(leading, LeadingSlash::Add) {
        push_with_added_leading_slash(path, out);
        return;
    }
    // The empty part before a leading slash, and the second of a UNC root's.
    let kept_leading_parts = if is_unc_root(path) { 2 } else { 1 };
    push_collapsed_parts(path, kept_leading_parts, out);
}

fn push_with_added_leading_slash<'a>(path: &'a str, out: &mut Vec<&'a str>) {
    out.push("");
    if path.is_empty() {
        out.push("");
        return;
    }
    if let Some(after_slash) = path.strip_prefix('/') {
        let preserve_unc =
            cfg!(windows) && !after_slash.is_empty() && !after_slash.starts_with('/');
        if preserve_unc {
            out.push("");
        }
        push_collapsed_parts(after_slash, 0, out);
        return;
    }
    push_collapsed_parts(path, 0, out);
}

fn is_unc_root(path: &str) -> bool {
    cfg!(windows)
        && path
            .strip_prefix("//")
            .filter(|suffix| !suffix.is_empty())
            .is_some_and(|suffix| !suffix.starts_with('/'))
}

/// Pushes the non-empty parts of `path`, its last part, and its first
/// `kept_leading_parts` parts even when they are empty.
fn push_collapsed_parts<'a>(path: &'a str, kept_leading_parts: usize, out: &mut Vec<&'a str>) {
    let mut parts = path.split('/').enumerate().peekable();
    while let Some((index, part)) = parts.next() {
        let is_last = parts.peek().is_none();
        if !part.is_empty() || index < kept_leading_parts || is_last {
            out.push(part);
        }
    }
}
