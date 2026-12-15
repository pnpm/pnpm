use super::{
    FsRead,
    ListedEntry,
    PackageRules,
    files_field,
    rule::IgnoreRule,
};
use std::{
    ffi::OsStr,
    io,
    path::{
        Component,
        Path,
    },
};

/// The rules [`read_dir_ignore_file`] reads, and which file they came from.
pub(super) struct DirIgnoreFile {
    pub(super) rules: Vec<IgnoreRule>,
    /// Whether the rules are `dir`'s `.npmignore`, which replaces the
    /// ignore files of the workspace directories above a package.
    pub(super) is_npmignore: bool,
}

pub(super) fn root_rules<Sys: FsRead>(
    pkg_dir: &Path,
    options: PackageRules<'_>,
) -> io::Result<files_field::FilesMatcher> {
    let files = options.manifest.get("files").and_then(serde_json::Value::as_array);
    let mut matcher = files_field::compile_files_rules(
        pkg_dir,
        files
            .map(Vec::as_slice)
            .unwrap_or(&[][..]),
    );
    if files.is_none() {
        let own = read_dir_ignore_file::<Sys>(pkg_dir)?;
        matcher.rules = if own.is_npmignore {
            own.rules
        } else {
            let mut rules = inherited_rules::<Sys>(pkg_dir, options.workspace_dir)?;
            rules.extend(own.rules);
            rules
        };
    }
    matcher.rules.extend(root_required_rules());
    matcher.rules.extend(
        crate::required_field_paths(options.manifest)
            .iter()
            .map(|path| IgnoreRule::reinclude_path(path)),
    );
    if let Some(config_path) = crate::pnpm_config_path(options.manifest) {
        matcher.named_files.insert(config_path);
    }
    if options.include_alternate_manifests {
        matcher.rules.extend(["!/package.yaml", "!/package.json5"].map(
            IgnoreRule::parse_ascii_case,
        ));
    }
    Ok(matcher)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum IgnoreSource {
    None,
    Regular,
    CheckMetadata,
}

impl IgnoreSource {
    fn is_present(self) -> bool {
        self != Self::None
    }
}

/// Reads `.npmignore` or `.gitignore` in `dir` only if `entries` contains one,
/// skipping stats and opens on directories that have neither.
pub(super) fn read_dir_rules_from_entries<Sys: FsRead>(
    dir: &Path,
    entries: &[ListedEntry],
) -> io::Result<Vec<IgnoreRule>> {
    let mut npmignore = IgnoreSource::None;
    let mut gitignore = IgnoreSource::None;
    for listed in entries {
        let npm_candidate = classify_ignore_entry(listed, ".npmignore");
        if npm_candidate.is_present() {
            npmignore = npm_candidate;
            continue;
        }
        let git_candidate = classify_ignore_entry(listed, ".gitignore");
        if git_candidate.is_present() {
            gitignore = git_candidate;
        }
    }
    if npmignore.is_present()
        && let Some(content) = read_ignore_file::<Sys>(&dir.join(".npmignore"), npmignore)?
    {
        return Ok(parse_ignore_rules(&content));
    }
    if gitignore.is_present()
        && let Some(content) = read_ignore_file::<Sys>(&dir.join(".gitignore"), gitignore)?
    {
        return Ok(parse_ignore_rules(&content));
    }
    Ok(Vec::new())
}

fn classify_ignore_entry(listed: &ListedEntry, expected: &str) -> IgnoreSource {
    let exact = listed.name == expected;
    if !exact && !matches_ignore_name_folded(&listed.name, expected) {
        return IgnoreSource::None;
    }
    match listed.entry.file_type() {
        Ok(file_type) if file_type.is_file() => {
            if exact {
                IgnoreSource::Regular
            } else {
                IgnoreSource::CheckMetadata
            }
        }
        Ok(file_type) if file_type.is_symlink() => IgnoreSource::CheckMetadata,
        Ok(_) => IgnoreSource::None,
        Err(_) => IgnoreSource::CheckMetadata,
    }
}

fn matches_ignore_name_folded(name: &OsStr, expected: &str) -> bool {
    cfg!(any(windows, target_os = "macos"))
        && name
            .to_str()
            .is_some_and(|text| text.eq_ignore_ascii_case(expected))
}

fn read_dir_rules<Sys: FsRead>(dir: &Path) -> io::Result<Vec<IgnoreRule>> {
    Ok(read_dir_ignore_file::<Sys>(dir)?.rules)
}

fn read_dir_ignore_file<Sys: FsRead>(dir: &Path) -> io::Result<DirIgnoreFile> {
    if let Some(content) =
        read_ignore_file::<Sys>(&dir.join(".npmignore"), IgnoreSource::CheckMetadata)?
    {
        return Ok(DirIgnoreFile { rules: parse_ignore_rules(&content), is_npmignore: true });
    }
    let content = read_ignore_file::<Sys>(&dir.join(".gitignore"), IgnoreSource::CheckMetadata)?
        .unwrap_or_default();
    Ok(DirIgnoreFile { rules: parse_ignore_rules(&content), is_npmignore: false })
}

fn parse_ignore_rules(content: &[u8]) -> Vec<IgnoreRule> {
    String::from_utf8_lossy(content)
        .lines()
        .map(trim_ignore_line)
        .filter(|line| !line.is_empty())
        .filter(|line| !line.starts_with('#'))
        .map(IgnoreRule::parse)
        .collect()
}

/// The contents of the ignore file at `path`, or `None` when it is not a file,
/// including when it is removed before it is read.
fn read_ignore_file<Sys: FsRead>(path: &Path, source: IgnoreSource) -> io::Result<Option<Vec<u8>>> {
    if matches!(source, IgnoreSource::CheckMetadata) && !path.is_file() {
        return Ok(None);
    }
    match Sys::read(path) {
        Ok(content) => Ok(Some(content)),
        Err(error) if is_missing_or_non_file(path, &error) => Ok(None),
        Err(error) => Err(error),
    }
}

fn is_missing_or_non_file(path: &Path, error: &io::Error) -> bool {
    if pnpm_fs::is_not_found(error)
        || matches!(error.kind(), io::ErrorKind::IsADirectory | io::ErrorKind::NotADirectory)
    {
        return true;
    }
    // Opening a directory (or symlink to one) on Windows fails with
    // `PermissionDenied`. Fall back to `is_file` there so unreadable files
    // still surface `PermissionDenied`.
    cfg!(windows) && error.kind() == io::ErrorKind::PermissionDenied && !path.is_file()
}

/// Trims a line the way ignore-walk's `String.prototype.trim` does: unlike
/// [`str::trim`], that also strips U+FEFF.
fn trim_ignore_line(line: &str) -> &str {
    line.trim_matches(|ch: char| ch.is_whitespace() || ch == '\u{feff}')
}

fn inherited_rules<Sys: FsRead>(
    pkg_dir: &Path,
    workspace_dir: Option<&Path>,
) -> io::Result<Vec<IgnoreRule>> {
    let mut rules = Vec::new();
    let Some(workspace_dir) = workspace_dir else { return Ok(rules) };
    let Some(parent_rel) = pkg_dir
        .parent()
        .map(|parent| parent.strip_prefix(workspace_dir))
        .and_then(Result::ok)
    else {
        return Ok(rules);
    };
    let mut current = workspace_dir.to_path_buf();
    rules.extend(read_dir_rules::<Sys>(&current)?);
    for component in parent_rel.components() {
        // A component other than `Normal` means a non-canonical path; stop
        // rather than read ignore files outside the workspace.
        let Component::Normal(segment) = component else { break };
        current.push(segment);
        rules.extend(read_dir_rules::<Sys>(&current)?);
    }
    Ok(rules)
}

fn root_required_rules() -> impl Iterator<Item = IgnoreRule> {
    [
        "!/package.json",
        "!/readme{,.*[^~$]}",
        "!/copying{,.*[^~$]}",
        "!/license{,.*[^~$]}",
        "!/licence{,.*[^~$]}",
    ]
    .into_iter()
    .map(IgnoreRule::parse_ascii_case)
}
