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
    let preserve_unc = is_unc_root(path);
    push_collapsed_parts(path, true, preserve_unc, out);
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
        push_collapsed_parts(after_slash, false, false, out);
        return;
    }
    push_collapsed_parts(path, false, false, out);
}

fn is_unc_root(path: &str) -> bool {
    cfg!(windows)
        && path
            .strip_prefix("//")
            .filter(|suffix| !suffix.is_empty())
            .is_some_and(|suffix| !suffix.starts_with('/'))
}

fn push_collapsed_parts<'a>(
    path: &'a str,
    keep_first: bool,
    keep_second: bool,
    out: &mut Vec<&'a str>,
) {
    let mut parts = path.split('/').enumerate().peekable();
    while let Some((index, part)) = parts.next() {
        let is_last = parts.peek().is_none();
        if !part.is_empty() || (keep_first && index == 0) || is_last || (keep_second && index == 1)
        {
            out.push(part);
        }
    }
}
