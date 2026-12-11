// pnpm patch, see "Glob components with a literal leading dot" in PNPM_PATCH.md.

use std::path::{
    Component,
    Path,
    PathBuf,
    is_separator,
};

use glob::{
    MatchOptions,
    Pattern,
    PatternError,
};

/// Expands `pattern` as [`glob::glob_with`] does, except that a component
/// with a literal leading `.` matches dot entries.
///
/// With `require_literal_leading_dot`, `glob::glob_with` drops every dot entry
/// from a directory listing before matching it, and adds `.` and `..` for such
/// a component. Here the component is matched against the directory's real
/// entries, so `.` and `..` are never returned.
pub(super) fn expand_glob(
    pattern: &str,
    options: MatchOptions,
) -> Result<Vec<PathBuf>, PatternError> {
    // Building the iterator validates every component and reads nothing.
    let glob_paths = glob::glob_with(pattern, options)?;
    let Some(split) = DotComponentSplit::find(pattern) else {
        return Ok(glob_paths.filter_map(Result::ok).collect());
    };
    let matcher = Pattern::new(split.component)?;
    let mut paths = Vec::new();
    for parent in split.parents(options)? {
        for name in matching_entry_names(&parent, &matcher, options) {
            let path = parent.join(name);
            let Some(rest) = split.rest else {
                paths.push(path);
                continue;
            };
            if let Some(path) = path.to_str() {
                let rest_pattern = format!("{}/{rest}", escape_path(path));
                paths.extend(expand_glob(&rest_pattern, options)?);
            }
        }
    }
    Ok(paths)
}

/// A pattern split around its first component that has a literal leading `.`
/// and a glob metacharacter.
struct DotComponentSplit<'a> {
    /// Everything before `component`, with its trailing separator.
    parent: &'a str,
    component: &'a str,
    /// What follows the separator after `component`, if there is one.
    rest: Option<&'a str>,
}

impl<'a> DotComponentSplit<'a> {
    fn find(pattern: &'a str) -> Option<Self> {
        let mut start = 0;
        for component in pattern.split(is_separator) {
            let end = start + component.len();
            if component.starts_with('.') && has_metachars(component) {
                return Some(Self {
                    parent: &pattern[..start],
                    component,
                    rest: pattern.get(end + 1..),
                });
            }
            start = end + 1;
        }
        None
    }

    fn parents(&self, options: MatchOptions) -> Result<Vec<PathBuf>, PatternError> {
        let mut parents = glob_dirs(self.parent, options)?;
        parents.sort();
        parents.dedup();
        Ok(parents)
    }
}

/// The directories that `pattern`, which ends with a separator, matches.
fn glob_dirs(pattern: &str, options: MatchOptions) -> Result<Vec<PathBuf>, PatternError> {
    if !has_metachars(pattern) {
        return Ok(vec![PathBuf::from(pattern)]);
    }
    let mut dirs: Vec<PathBuf> =
        glob::glob_with(pattern, options)?.filter_map(Result::ok).collect();
    // A trailing `**` also stands for no directory at all, which
    // `glob::glob_with` yields only when another component follows it.
    let without_globstar = pattern
        .strip_suffix(is_separator)
        .and_then(|pattern| pattern.strip_suffix("**"))
        .filter(|base| base.ends_with(is_separator));
    if let Some(base) = without_globstar {
        dirs.extend(glob_dirs(base, options)?);
    }
    Ok(dirs)
}

/// Escapes the glob metacharacters of `path`, except in a Windows path prefix
/// such as `\\?\C:`, which `glob` reads only when it is unescaped.
fn escape_path(path: &str) -> String {
    let prefix_len = match Path::new(path).components().next() {
        Some(Component::Prefix(prefix)) => prefix.as_os_str().len(),
        _ => 0,
    };
    let (prefix, rest) = path.split_at(prefix_len);
    format!("{prefix}{}", Pattern::escape(rest))
}

fn has_metachars(text: &str) -> bool {
    text.contains(['?', '*', '['])
}

/// The names in `dir` that `matcher` matches, sorted. An unreadable `dir` has none.
fn matching_entry_names(dir: &Path, matcher: &Pattern, options: MatchOptions) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| matcher.matches_with(name, options))
        .collect();
    names.sort();
    names
}
