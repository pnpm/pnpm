use super::{
    BuildPipelineTaskGraphOptions,
    BuildTaskGraphOptions,
    ReadTaskDeclaration,
    TaskDeclaration,
    TaskGraph,
    TaskKey,
    TaskNode,
    synchronous::task_concurrency,
};
use indexmap::IndexMap;
use std::{
    collections::{
        HashSet,
        VecDeque,
    },
    path::{
        Path,
        PathBuf,
    },
};

/// Build the graph of tasks the invocation runs: a task named `task_name`
/// in every requested project, plus every task those transitively pull in
/// through `dependsOn`. A task with no `tasks` entry behaves as
/// `dependsOn: ['^<its own name>']`: plain topological order over the
/// project graph.
pub fn build_task_graph<SelectScripts, Declaration>(
    options: &BuildTaskGraphOptions<'_, SelectScripts, Declaration>,
) -> TaskGraph
where
    SelectScripts: Fn(&Path, &str) -> Vec<String>,
{
    let options = SeededBuildOptions {
        project_dependencies: options.project_dependencies,
        select_scripts: &options.select_scripts,
        task_names: std::slice::from_ref(&options.task_name),
        requested_projects: options.requested_projects,
        tasks: options.tasks,
        declaration: options.declaration,
        is_selector_task: options.is_selector_task,
    };
    options.build()
}

/// [`build_task_graph`] for a `pnpm pipeline` invocation, which requests
/// several task names at once across the requested projects.
pub fn build_pipeline_task_graph<SelectScripts, Declaration>(
    options: &BuildPipelineTaskGraphOptions<'_, SelectScripts, Declaration>,
) -> TaskGraph
where
    SelectScripts: Fn(&Path, &str) -> Vec<String>,
{
    let seeded = SeededBuildOptions {
        project_dependencies: options.project_dependencies,
        select_scripts: &options.select_scripts,
        task_names: options.task_names,
        requested_projects: options.requested_projects,
        tasks: options.tasks,
        declaration: options.declaration,
        is_selector_task: options.is_selector_task,
    };
    seeded.build()
}

struct SeededBuildOptions<'a, SelectScripts, Declaration>
where
    SelectScripts: Fn(&Path, &str) -> Vec<String>,
{
    project_dependencies: &'a IndexMap<PathBuf, Vec<PathBuf>>,
    select_scripts: &'a SelectScripts,
    task_names: &'a [&'a str],
    requested_projects: Option<&'a [PathBuf]>,
    tasks: Option<&'a IndexMap<String, Declaration>>,
    declaration: ReadTaskDeclaration<Declaration>,
    is_selector_task: fn(&str) -> bool,
}

impl<SelectScripts, Declaration> SeededBuildOptions<'_, SelectScripts, Declaration>
where
    SelectScripts: Fn(&Path, &str) -> Vec<String>,
{
    fn build(&self) -> TaskGraph {
        let mut graph: TaskGraph = IndexMap::new();
        let mut queue = self.seed_queue();
        while let Some((project, task_name, requested)) = queue.pop_front() {
            let key = TaskKey { project: project.clone(), task_name: task_name.clone() };
            if let Some(existing) = graph.get_mut(&key) {
                existing.requested |= requested;
                continue;
            }
            let settings = self.task_settings(&task_name);
            let scripts = (self.select_scripts)(&project, &task_name);
            // The pass-through task of a project an expanded selector
            // matched nothing in: nothing names it, so it orders nothing.
            let dependencies = if scripts.is_empty() && self.expands_selector(&task_name) {
                Vec::new()
            } else {
                self.dependency_keys(&project, &task_name, settings)
            };
            queue.extend(
                dependencies
                    .iter()
                    .map(|dependency| {
                        (dependency.project.clone(), dependency.task_name.clone(), false)
                    }),
            );
            graph.insert(
                key,
                TaskNode {
                    project,
                    task_name,
                    concurrency: settings.and_then(task_concurrency),
                    scripts,
                    requested,
                    dependencies,
                },
            );
        }
        graph
    }

    fn task_settings(&self, task_name: &str) -> Option<TaskDeclaration<'_>> {
        self.tasks
            .and_then(|tasks| tasks.get(task_name))
            .map(self.declaration)
    }

    /// Every requested task of every seed project, which is either the
    /// explicitly requested projects or the whole workspace.
    fn seed_queue(&self) -> VecDeque<(PathBuf, String, bool)> {
        let seed_projects: Vec<&PathBuf> = match self.requested_projects {
            Some(requested) => requested.iter().collect(),
            None => self.project_dependencies.keys().collect(),
        };
        seed_projects
            .into_iter()
            .flat_map(|project| {
                self.task_names
                    .iter()
                    .flat_map(|task_name| self.seed_task_names(project, task_name))
                    .map(|task_name| (project.clone(), task_name, true))
            })
            .collect()
    }

    /// The tasks a requested name seeds in `project`. A `RegExp` selector
    /// seeds one task per script it matches when `tasks` are declared, so
    /// each matched script resolves the `dependsOn` declared for its own
    /// name and matched scripts that depend on each other run in order. A
    /// project with no matching script keeps a pass-through task under the
    /// selector name.
    fn seed_task_names(&self, project: &Path, task_name: &str) -> Vec<String> {
        if self.expands_selector(task_name) {
            let scripts = (self.select_scripts)(project, task_name);
            if !scripts.is_empty() {
                return scripts;
            }
        }
        vec![task_name.to_string()]
    }

    /// Whether `task_name` is a `RegExp` selector the graph expands into the
    /// scripts it matches. An exact `tasks` entry under the selector string
    /// itself keeps it a single task governed by that entry.
    fn expands_selector(&self, task_name: &str) -> bool {
        self.tasks.is_some()
            && self.task_settings(task_name).is_none()
            && (self.is_selector_task)(task_name)
    }

    /// The tasks `task_name` at `project` depends on, in declaration order
    /// and deduplicated.
    fn dependency_keys(
        &self,
        project: &Path,
        task_name: &str,
        settings: Option<TaskDeclaration<'_>>,
    ) -> Vec<TaskKey> {
        let entries: Vec<String> = match settings {
            Some(settings) => settings.depends_on.map(<[String]>::to_vec).unwrap_or_default(),
            None => vec![format!("^{task_name}")],
        };
        let mut dependencies: Vec<TaskKey> = Vec::new();
        let mut seen: HashSet<TaskKey> = HashSet::new();
        for entry in &entries {
            for dependency in self.entry_keys(entry, project) {
                if seen.insert(dependency.clone()) {
                    dependencies.push(dependency);
                }
            }
        }
        dependencies
    }

    /// The tasks one `dependsOn` entry names: a `^`-prefixed entry fans out
    /// over the project's dependencies, anything else names a task in the
    /// same project.
    fn entry_keys(&self, entry: &str, project: &Path) -> Vec<TaskKey> {
        let Some(dependency_task_name) = entry.strip_prefix('^') else {
            return vec![TaskKey { project: project.to_path_buf(), task_name: entry.to_string() }];
        };
        self.project_dependencies
            .get(project)
            .into_iter()
            .flatten()
            .map(|dependency_project| TaskKey {
                project: dependency_project.clone(),
                task_name: dependency_task_name.to_string(),
            })
            .collect()
    }
}
