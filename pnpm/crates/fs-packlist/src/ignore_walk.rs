//! Port of [`ignore-walk`](https://github.com/npm/ignore-walk) as
//! npm-packlist configures it. Every directory's rules see each entry
//! together with the rules of its ancestors, so a negation such as
//! `!lib/**` re-includes files under a directory that `*` excluded.

pub(crate) mod files_field;

mod default_rules;
mod dir_rules;
mod ignore_files;
mod rule;
mod segment;
#[cfg(test)]
mod tests;

use crate::ALWAYS_EXCLUDED_DIR_SEGMENTS;
use default_rules::DirDefaults;
use dir_rules::{
    CheckScope,
    CompiledRules,
    DirRules,
};
use ignore_files::{
    read_dir_rules_from_entries,
    root_rules,
};
use rule::{
    MatchScratch,
    PathSuffix,
};
use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs,
    io,
    marker::PhantomData,
    ops::{
        Bound,
        Range,
    },
    path::{
        Path,
        PathBuf,
    },
};

/// Lists the entries of a directory, like [`fs::read_dir`].
pub(crate) trait FsReadDir {
    fn read_dir(path: &Path) -> io::Result<impl Iterator<Item = io::Result<fs::DirEntry>>>;
}

/// Reads a file, like [`fs::read`].
pub(crate) trait FsRead {
    fn read(path: &Path) -> io::Result<Vec<u8>>;
}

pub(crate) struct Host;

impl FsReadDir for Host {
    fn read_dir(path: &Path) -> io::Result<impl Iterator<Item = io::Result<fs::DirEntry>>> {
        fs::read_dir(path)
    }
}

impl FsRead for Host {
    fn read(path: &Path) -> io::Result<Vec<u8>> {
        fs::read(path)
    }
}

/// How many times [`list_dir`] reads a directory whose listing keeps failing
/// with `NotFound`.
const LISTING_ATTEMPTS: usize = 8;

#[derive(Clone, Copy)]
pub(crate) struct PackageRules<'a> {
    pub workspace_dir: Option<&'a Path>,
    pub manifest: &'a serde_json::Value,
    /// Alternate manifests are required only for the package being packed.
    pub include_alternate_manifests: bool,
}

/// Calls `on_file` with every non-directory entry under `pkg_dir` that the
/// ignore rules keep. It does not descend into a top-level `node_modules` or
/// into a version-control directory, and does not follow symlinks.
///
/// An entry below `pkg_dir` that is removed while the walk reads it is not
/// part of the package and is skipped. A missing `pkg_dir` is an error.
pub(crate) fn walk_files<Sys: FsReadDir + FsRead>(
    pkg_dir: &Path,
    options: PackageRules<'_>,
    on_file: &mut dyn FnMut(PathBuf, &str, fs::FileType),
) -> io::Result<()> {
    let matcher = root_rules::<Sys>(pkg_dir, options)?;
    let root_rules = CompiledRules::new(matcher.rules);
    let root = DirRules {
        parent: None,
        depth: 0,
        named_only: false,
        has_exclusions: root_rules.has_exclusions,
        defaults: DirDefaults::root(),
        rules: root_rules,
        exact: false,
    };
    let mut walker = Walker::<Sys> {
        named_files: (!matcher.named_files.is_empty()).then_some(&matcher.named_files),
        on_file,
        rel_path: String::new(),
        dir_seg_ranges: Vec::new(),
        scratch: MatchScratch::default(),
        sys: PhantomData,
    };
    let Some(entries) = list_dir::<Sys>(pkg_dir, DirPresence::Required)? else {
        return Ok(());
    };
    walker.walk_entries(&entries, &root, 0)
}

struct Walker<'a, Sys> {
    named_files: Option<&'a BTreeSet<String>>,
    on_file: &'a mut dyn FnMut(PathBuf, &str, fs::FileType),
    rel_path: String,
    dir_seg_ranges: Vec<Range<usize>>,
    scratch: MatchScratch,
    sys: PhantomData<Sys>,
}

impl<Sys: FsReadDir + FsRead> Walker<'_, Sys> {
    fn walk_entries(
        &mut self,
        entries: &[ListedEntry],
        rules: &DirRules<'_>,
        depth: usize,
    ) -> io::Result<()> {
        for entry in entries {
            self.visit_entry(entry, rules, depth)?;
        }
        Ok(())
    }

    fn visit_entry(
        &mut self,
        listed: &ListedEntry,
        rules: &DirRules<'_>,
        depth: usize,
    ) -> io::Result<()> {
        let name = listed.name.to_string_lossy();
        if name == ".npmrc" || is_pruned(&name, depth) {
            return Ok(());
        }
        let included = self.included(rules, &name);
        let kept = self.kept(&name, included);
        if !kept.as_file && !kept.as_dir {
            return Ok(());
        }
        let file_type = match listed.entry.file_type() {
            Err(error) if pnpm_fs::is_not_found(&error) => return Ok(()),
            file_type => file_type?,
        };
        if !file_type.is_dir() {
            if kept.as_file {
                let prev_len = self.push_rel_segment(&name);
                (self.on_file)(listed.entry.path(), &self.rel_path, file_type);
                self.rel_path.truncate(prev_len);
            }
            return Ok(());
        }
        if kept.as_dir {
            self.walk_child_dir(&listed.entry.path(), rules, &name, included, depth)?;
        }
        Ok(())
    }

    fn included(&mut self, rules: &DirRules<'_>, name: &str) -> Included {
        if rules.named_only {
            return Included { as_file: false, as_dir: false };
        }
        let may_match_defaults = rules.defaults.entry_may_match(name);
        if !rules.has_exclusions && !may_match_defaults {
            return Included { as_file: true, as_dir: true };
        }
        eval_with_segs(&self.rel_path, &self.dir_seg_ranges, name, |segs| {
            rules.includes(
                segs,
                PathSuffix::None,
                CheckScope::Both,
                may_match_defaults,
                &mut self.scratch,
            )
        })
    }

    /// What the walk keeps of the entry `name`: what its rules include, plus a
    /// named file and the directories leading to one.
    fn kept(&mut self, name: &str, included: Included) -> Included {
        if included.as_file && included.as_dir {
            return included;
        }
        let named = self.named(name);
        Included {
            as_file: included.as_file || named == Named::File,
            as_dir: included.as_dir || named == Named::Ancestor,
        }
    }

    /// How `named_files` refers to the entry `name` in the current directory.
    fn named(&mut self, name: &str) -> Named {
        let Some(named_files) = self.named_files else { return Named::No };
        let prev_len = self.push_rel_segment(name);
        let result = if named_files.contains(self.rel_path.as_str()) {
            Named::File
        } else {
            self.rel_path.push('/');
            let holds_named = named_files
                .range::<str, _>((Bound::Included(self.rel_path.as_str()), Bound::Unbounded))
                .next()
                .is_some_and(|path| path.starts_with(self.rel_path.as_str()));
            if holds_named { Named::Ancestor } else { Named::No }
        };
        self.rel_path.truncate(prev_len);
        result
    }

    fn push_rel_segment(&mut self, name: &str) -> usize {
        let prev_len = self.rel_path.len();
        if !self.rel_path.is_empty() {
            self.rel_path.push('/');
        }
        self.rel_path.push_str(name);
        prev_len
    }

    fn walk_child_dir(
        &mut self,
        path: &Path,
        parent: &DirRules<'_>,
        name: &str,
        included: Included,
        depth: usize,
    ) -> io::Result<()> {
        let Some(entries) = list_dir::<Sys>(path, DirPresence::MayBeMissing)? else {
            return Ok(());
        };
        let named_only = !included.as_dir;
        let rules = if named_only || entries.is_empty() {
            CompiledRules::default()
        } else {
            CompiledRules::new(read_dir_rules_from_entries::<Sys>(path, &entries)?)
        };
        let defaults = parent.defaults.child(name);
        let exact = !named_only && self.child_is_exact(parent, name, included, &defaults);
        let prev_rel_len = self.push_rel_segment(name);
        let seg_start = if prev_rel_len == 0 { 0 } else { prev_rel_len + 1 };
        self.dir_seg_ranges.push(seg_start..self.rel_path.len());
        let child = DirRules {
            parent: Some(parent),
            depth: depth + 1,
            named_only,
            has_exclusions: parent.has_exclusions || rules.has_exclusions,
            defaults,
            rules,
            exact,
        };
        let result = self.walk_entries(&entries, &child, depth + 1);
        self.dir_seg_ranges.pop();
        self.rel_path.truncate(prev_rel_len);
        result
    }

    fn child_is_exact(
        &mut self,
        parent: &DirRules<'_>,
        name: &str,
        included: Included,
        defaults: &DirDefaults,
    ) -> bool {
        if included.as_file {
            return true;
        }
        eval_with_segs(&self.rel_path, &self.dir_seg_ranges, name, |segs| {
            parent.includes(
                segs,
                PathSuffix::TrailingSlash,
                CheckScope::FileOnly,
                defaults.has_candidate_segment,
                &mut self.scratch,
            )
            .as_file
        })
    }
}

fn eval_with_segs<Out>(
    rel_path: &str,
    dir_seg_ranges: &[Range<usize>],
    name: &str,
    run: impl FnOnce(&[&str]) -> Out,
) -> Out {
    let seg_count = dir_seg_ranges.len() + 1;
    let mut stack_buf = [""; 32];
    let mut heap_buf;
    let segs: &mut [&str] = if seg_count <= stack_buf.len() {
        &mut stack_buf[..seg_count]
    } else {
        heap_buf = vec![""; seg_count];
        &mut heap_buf
    };
    for (slot, range) in segs.iter_mut().zip(dir_seg_ranges) {
        *slot = &rel_path[range.clone()];
    }
    segs[seg_count - 1] = name;
    run(segs)
}

/// Whether a directory's rules include an entry, as a file and as a
/// directory that may hold included paths.
#[derive(Debug, Clone, Copy)]
struct Included {
    as_file: bool,
    as_dir: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Named {
    No,
    File,
    /// A directory that holds a named file.
    Ancestor,
}

#[derive(Clone, Copy)]
enum DirPresence {
    Required,
    MayBeMissing,
}

pub(super) struct ListedEntry {
    pub(super) entry: fs::DirEntry,
    pub(super) name: OsString,
}

/// The entries of `dir`, all read before any is visited. A listing that fails
/// with `NotFound` part-way is read again: on macOS, listings of a directory
/// that still exists have failed that way while another process renamed one
/// of its entries, so a listing that keeps failing is an error.
///
/// `None` when `dir` is missing and `presence` allows that. Otherwise opening
/// a missing `dir` fails without a retry.
fn list_dir<Sys: FsReadDir>(
    dir: &Path,
    presence: DirPresence,
) -> io::Result<Option<Vec<ListedEntry>>> {
    let may_be_missing = matches!(presence, DirPresence::MayBeMissing);
    let mut attempt = 1;
    loop {
        let listing = match Sys::read_dir(dir) {
            Err(error) if may_be_missing && pnpm_fs::is_not_found(&error) => return Ok(None),
            listing => listing?,
        };
        match collect_entries(listing) {
            Err(error) if pnpm_fs::is_not_found(&error) && attempt < LISTING_ATTEMPTS => {
                attempt += 1;
            }
            entries => return entries.map(Some),
        }
    }
}

fn collect_entries(
    listing: impl Iterator<Item = io::Result<fs::DirEntry>>,
) -> io::Result<Vec<ListedEntry>> {
    listing
        .map(|item| {
            let entry = item?;
            let name = entry.file_name();
            Ok(ListedEntry { entry, name })
        })
        .collect()
}

fn is_pruned(name: &str, depth: usize) -> bool {
    (depth == 0
        && (crate::is_lockfile_staging_file(name)
            || pnpm_fs::is_git_branch_lockfile_name(name)
            || matches!(
                name,
                "node_modules" | "package-lock.json" | "yarn.lock" | "pnpm-lock.yaml" | "bun.lockb",
            )))
        || ALWAYS_EXCLUDED_DIR_SEGMENTS.contains(&name)
}
