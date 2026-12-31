use super::{
    ChangeType,
    GetChangedProjectsOptions,
};
use crate::glob::DirGlob;
use indexmap::IndexMap;
use std::path::{
    Path,
    PathBuf,
};

pub(super) struct DiffScope<'a> {
    pub(super) git_dir: &'a Path,
    literal_dir: &'a Path,
    glob: Option<DirGlob>,
}

impl<'a> DiffScope<'a> {
    pub(super) fn new(opts: &GetChangedProjectsOptions<'a>) -> Self {
        let dir = opts.working_dir.unwrap_or(opts.workspace_dir);
        let mut git_dir = dir;
        if opts.use_glob_dir_filtering {
            // Git matches files. Limit its pathspec to the literal prefix and apply
            // the glob to project roots so that **/ can match zero directories.
            for path in dir
                .ancestors()
                .take_while(|path| !opts.workspace_dir.starts_with(path))
            {
                let Some(name) = path.file_name() else { continue };
                if name
                    .to_string_lossy()
                    .contains(['*', '?', '[', '{'])
                {
                    git_dir = path.parent().unwrap_or(opts.workspace_dir);
                }
            }
        }
        let glob = (git_dir != dir).then(|| {
            // Keep literal characters in the checkout path (e.g. repo[1]) out of the glob.
            let pattern = dir.strip_prefix(git_dir).expect("git_dir is an ancestor");
            // A trailing /* in a [since] selector also includes nested projects.
            if pattern.ends_with("*") {
                DirGlob::new(&pattern.with_file_name("**").to_string_lossy())
            } else {
                DirGlob::new(&pattern.to_string_lossy())
            }
        });
        Self { git_dir, literal_dir: dir, glob }
    }

    pub(super) fn contains(&self, project: &Path) -> bool {
        if project.starts_with(self.literal_dir) {
            return true;
        }
        let Some(glob) = &self.glob else { return false };
        project
            .strip_prefix(self.git_dir)
            .is_ok_and(|relative| glob.is_match(&relative.to_string_lossy()))
    }

    pub(super) fn owning_project(
        &self,
        repo_root: &Path,
        changed_dir: &Path,
        projects: &IndexMap<PathBuf, Option<ChangeType>>,
    ) -> Option<PathBuf> {
        // Resolve the nearest owner first. A non-matching child must not mark its parent changed.
        repo_root
            .join(changed_dir)
            .ancestors()
            .find(|dir| projects.contains_key(*dir))
            .filter(|dir| self.glob.is_none() || self.contains(dir))
            .map(Path::to_path_buf)
    }
}
