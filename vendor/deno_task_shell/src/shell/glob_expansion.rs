// pnpm patch, see "Glob components with a literal leading dot" in PNPM_PATCH.md.

use std::{
    fs,
    path::{
        Component,
        Path,
        PathBuf,
        is_separator,
    },
};

use glob::{
    MatchOptions,
    Pattern,
    PatternError,
};

/// Expands `pattern` against the file system, in the order `glob::glob_with`
/// returns its matches.
///
/// - A relative `pattern` is resolved in `cwd` and yields paths relative to it.
///   `cwd` is never read as a pattern.
/// - A component with a literal leading `.` matches dot entries, which
///   `glob::glob_with` drops when `require_literal_leading_dot` is set.
/// - `.` and `..` are matched only by a component that spells them out.
pub(super) fn expand_glob(
    cwd: &Path,
    pattern: &str,
    options: MatchOptions,
) -> Result<Vec<PathBuf>, PatternError> {
    Pattern::new(pattern)?;
    let root: PathBuf = Path::new(pattern)
        .components()
        .take_while(|component| matches!(component, Component::Prefix(_) | Component::RootDir))
        .collect();
    let root_len = root.to_str().map_or(0, str::len);
    // A relative pattern's leading or trailing `.` is left out of its matches,
    // as it is from the paths `glob::glob_with` yields once the working
    // directory is stripped. A trailing `.` still selects directories only.
    let is_relative = root_len == 0;
    let mut segments = Vec::new();
    for component in pattern[root_len..].split(is_separator) {
        let is_leading_cur_dir = is_relative && component == "." && segments.is_empty();
        // `.` after `**` names the directory `**` already stands for.
        let repeats_globstar =
            component == "." && matches!(segments.last(), Some(Segment::Globstar));
        if !component.is_empty() && !is_leading_cur_dir && !repeats_globstar {
            segments.push(Segment::parse(component)?);
        }
    }
    let mut require_dir = pattern.ends_with(is_separator);
    while is_relative && matches!(segments.last(), Some(Segment::Literal(name)) if name == ".") {
        segments.pop();
        require_dir = true;
    }
    let walk = Walk { cwd, options, require_dir, paths: Vec::new() };
    Ok(walk.run(root, &segments))
}

enum Segment {
    Literal(String),
    Globstar,
    Pattern(Pattern),
}

impl Segment {
    fn parse(component: &str) -> Result<Self, PatternError> {
        if component == "**" {
            Ok(Segment::Globstar)
        } else if component.contains(['?', '*', '[']) {
            Pattern::new(component).map(Segment::Pattern)
        } else {
            Ok(Segment::Literal(component.to_string()))
        }
    }
}

impl Segment {
    /// Whether an entry called `name` matches this segment. A literal follows
    /// `options.case_sensitive` here, as `glob::glob_with` matches the
    /// component after `**`.
    fn matches_name(&self, name: &str, options: MatchOptions) -> bool {
        match self {
            Segment::Literal(literal) if options.case_sensitive => literal == name,
            Segment::Literal(literal) => literal.eq_ignore_ascii_case(name),
            Segment::Globstar => false,
            Segment::Pattern(pattern) => pattern.matches_with(name, options),
        }
    }
}

struct Walk<'a> {
    cwd: &'a Path,
    options: MatchOptions,
    /// Whether the pattern ends with a separator, so only directories match.
    require_dir: bool,
    paths: Vec<PathBuf>,
}

struct Entry {
    name: String,
    entry: fs::DirEntry,
}

impl Entry {
    fn is_dir(&self) -> bool {
        match self.entry.file_type() {
            Ok(file_type) if file_type.is_symlink() => {
                fs::metadata(self.entry.path()).is_ok_and(|metadata| metadata.is_dir())
            }
            Ok(file_type) => file_type.is_dir(),
            Err(_) => false,
        }
    }
}

impl Walk<'_> {
    fn run(mut self, root: PathBuf, segments: &[Segment]) -> Vec<PathBuf> {
        self.walk(root, segments);
        // The component-wise order of paths is the order of a sorted
        // depth-first walk, which is what `glob::glob_with` yields.
        self.paths.sort();
        self.paths.dedup();
        self.paths
    }

    /// Matches `segments` below `path`, which every earlier segment matched.
    fn walk(&mut self, path: PathBuf, segments: &[Segment]) {
        let Some((segment, rest)) = segments.split_first() else {
            return;
        };
        match segment {
            Segment::Literal(name) => {
                let path = path.join(name);
                if !rest.is_empty() {
                    self.walk(path, rest);
                } else if self.literal_matches(&path) {
                    self.paths.push(path);
                }
            }
            Segment::Globstar => {
                let rest_start = rest
                    .iter()
                    .position(|segment| !matches!(segment, Segment::Globstar))
                    .unwrap_or(rest.len());
                self.walk_globstar(path, &rest[rest_start..]);
            }
            Segment::Pattern(_) => {
                let entries = self.entries(&path);
                self.walk_entries(&path, &entries, segments);
            }
        }
    }

    /// Matches the first of `segments` against the names of `entries`, which
    /// are the entries of `path`, and the others below each match.
    fn walk_entries(&mut self, path: &Path, entries: &[Entry], segments: &[Segment]) {
        let Some((segment, rest)) = segments.split_first() else {
            return;
        };
        if matches!(segment, Segment::Literal(name) if name == "..") {
            // No directory lists its parent as an entry.
            return self.walk(path.to_path_buf(), segments);
        }
        for entry in entries {
            if !segment.matches_name(&entry.name, self.options) {
                continue;
            }
            let path = path.join(&entry.name);
            if !rest.is_empty() {
                self.walk(path, rest);
            } else if !self.require_dir || entry.is_dir() {
                self.paths.push(path);
            }
        }
    }

    /// Matches `rest` in `path` and in every directory below it. With no
    /// `rest`, the directories below `path` are the matches.
    fn walk_globstar(&mut self, path: PathBuf, rest: &[Segment]) {
        let entries = self.entries(&path);
        self.walk_entries(&path, &entries, rest);
        for entry in &entries {
            let is_hidden =
                self.options.require_literal_leading_dot && entry.name.starts_with('.');
            if is_hidden || !entry.is_dir() {
                continue;
            }
            let path = path.join(&entry.name);
            if rest.is_empty() {
                self.paths.push(path.clone());
            }
            self.walk_globstar(path, rest);
        }
    }

    /// The entries of `path` with a UTF-8 name. An unreadable `path` has none.
    fn entries(&self, path: &Path) -> Vec<Entry> {
        let Ok(entries) = fs::read_dir(self.cwd.join(path)) else {
            return Vec::new();
        };
        entries
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                Some(Entry { name, entry })
            })
            .collect()
    }

    fn literal_matches(&self, path: &Path) -> bool {
        let path = self.cwd.join(path);
        if self.require_dir { path.is_dir() } else { fs::symlink_metadata(path).is_ok() }
    }
}
