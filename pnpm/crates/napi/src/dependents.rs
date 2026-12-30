//! `getDependents` / `renderDependents`: the engine side of `pnpm why`.
//!
//! Wraps [`pnpm_deps_inspection`], the crate `pnpm why` itself is built on,
//! so an embedder needs neither `@pnpm/deps.inspection.tree-builder` nor
//! `@pnpm/deps.inspection.list` (nor the `@pnpm/lockfile.fs` /
//! `@pnpm/installing.modules-yaml` readers they are fed from) to answer
//! "what pulls this package in?".
//!
//! The two halves stay separate exports, mirroring the two npm packages:
//! [`get_dependents`] reads the lockfile and returns the reverse trees as
//! plain JSON, and [`render_dependents`] turns those trees into terminal,
//! parseable, or JSON output. Splitting them is what makes the TypeScript
//! `nameFormatter` callback unnecessary, the tree walk is synchronous Rust
//! and cannot call back into JS, so an embedder that renames nodes asks for
//! the manifest fields it renames by (`manifestFields`), rewrites
//! `displayName` on the returned JSON, and hands the trees back to be
//! rendered.

use std::{
    collections::{
        BTreeMap,
        HashMap,
    },
    path::{
        Path,
        PathBuf,
    },
};

use napi_derive::napi;
use pnpm_deps_inspection::{
    MAX_WALK_DEPTH,
    build::{
        LoadedState,
        importer_root_ids,
        read_project_manifest,
        safe_importer_dir,
    },
    dependents::{
        BuildDependentsOptions,
        DependencySpecifiers,
        DependentNode,
        DependentsTree,
        ImporterInfo,
        build_dependents_tree,
    },
    dependents_render::{
        RenderDependentsOptions,
        render_dependents_json,
        render_dependents_parseable,
        render_dependents_tree,
    },
    graph::{
        BoundPeerEdges,
        BuildGraphOptions,
        build_dependency_graph,
    },
    search::Searcher,
};
use pnpm_lockfile::{
    Lockfile,
    PeerEdgeOptions,
    WantedLockfileSelection,
};
use pnpm_matcher::create_matcher;
use pnpm_modules_yaml::{
    DEFAULT_VIRTUAL_STORE_DIR_MAX_LENGTH,
    IncludedDependencies,
};

use crate::error::report_to_napi_error;

/// Inputs for [`get_dependents`].
#[napi(object)]
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::too_many_struct_fields,
        reason = "The fields mirror the public JavaScript object exposed by the NAPI addon."
    )
)]
pub struct DependentsOptions {
    /// Lockfile / workspace root directory.
    pub dir: String,
    /// Package selectors to search for: a name, or `name@range`.
    pub packages: Vec<String>,
    /// Importer directories to walk from. Absolute, or relative to `dir`.
    /// Omitted means every importer the lockfile records.
    pub project_dirs: Option<Vec<String>>,
    /// Importer-id patterns to skip when `project_dirs` is omitted, in
    /// pnpm's `hoistPattern` glob syntax (`*` is the only wildcard). Lets a
    /// host keep its own generated importers (Bit's `.bit_roots` projects)
    /// out of the answer without reading the lockfile itself to
    /// enumerate the rest.
    pub exclude_project_patterns: Option<Vec<String>>,
    /// `node_modules` directory. Defaults to `<dir>/node_modules`.
    pub modules_dir: Option<String>,
    /// Whether to follow `dependencies` edges. Defaults to `true`.
    pub include_dependencies: Option<bool>,
    /// Whether to follow `devDependencies` edges. Defaults to `true`.
    pub include_dev_dependencies: Option<bool>,
    /// Whether to follow `optionalDependencies` edges. A project's own
    /// `optionalDependencies` also need `include_dependencies`. Defaults to
    /// `true`.
    pub include_optional_dependencies: Option<bool>,
    /// Registry routes (`{ default: url, '@scope': url }`), used to
    /// reconstruct tarball URLs. Defaults to the public npm registry.
    pub registries: Option<HashMap<String, String>>,
    /// Fallback when `.modules.yaml` records no value.
    pub virtual_store_dir_max_length: Option<u32>,
    /// `package.json` fields to project onto every package node of the
    /// tree, as `manifest`. Nodes whose manifest is missing (and every
    /// workspace-project node) carry none.
    pub manifest_fields: Option<Vec<String>>,
    /// Whether to fill each dependent's `requires`. Defaults to `false`,
    /// which reads no dependency manifest for it.
    pub include_requires: Option<bool>,
    /// Whether a `devDependencies` entry of the root importer provides a peer to
    /// every importer when a walk that leaves out a group decides which
    /// optional-peer edges to skip. Defaults to `false`.
    pub resolve_peers_from_workspace_root: Option<bool>,
    /// Whether to leave out the packages reached only as a resolved peer
    /// dependency, as `pnpm why --exclude-peers` does. Defaults to `false`.
    pub exclude_peer_dependencies: Option<bool>,
}

/// Inputs for [`render_dependents`].
#[napi(object)]
pub struct RenderDependentsInput {
    /// `"tree"` (the default), `"parseable"`, or `"json"`.
    pub format: Option<String>,
    /// Max display depth. Omitted renders the whole tree.
    pub depth: Option<u32>,
    /// Include description / repository / homepage / path for each root.
    pub long: Option<bool>,
}

/// Every package matching `packages`, each with the reverse tree of what
/// depends on it. Returns an empty array when the directory has no
/// lockfile, an un-installed workspace has no dependents to report,
/// which is an answer, not an error.
#[napi]
pub async fn get_dependents(options: DependentsOptions) -> napi::Result<serde_json::Value> {
    pnpm_package_manager::configure_rayon_pool();
    tokio::task::spawn_blocking(move || build_trees(&options)).await
        .map_err(|join_error| {
            napi::Error::from_reason(format!(
                "getDependents task panicked or was cancelled: {join_error}",
            ))
        })?
        .and_then(|trees| {
            serde_json::to_value(trees)
                .map_err(|err| {
                    napi::Error::from_reason(format!("serializing the dependents trees: {err}"))
                })
        })
}

/// Render trees produced by [`get_dependents`] (after any `displayName`
/// rewriting the caller applied) as terminal, parseable, or JSON output.
/// Synchronous: rendering is pure string work over data the caller already
/// holds, apart from the `package.json` reads `long` asks for.
#[napi]
pub fn render_dependents(
    trees: serde_json::Value,
    options: Option<RenderDependentsInput>,
) -> napi::Result<String> {
    reject_over_deep_trees(&trees)?;
    let trees: Vec<DependentsTree> = deserialize_trees(trees)
        .map_err(|err| {
            napi::Error::from_reason(format!("the trees argument is not a dependents tree: {err}"))
        })?;
    let options =
        options.unwrap_or(RenderDependentsInput { format: None, depth: None, long: None });
    let render_opts = RenderDependentsOptions {
        long: options.long.unwrap_or(false),
        depth: options.depth.map(|depth| depth as usize),
    };
    Ok(match options.format.as_deref() {
        None | Some("tree") => render_dependents_tree(&trees, &render_opts),
        Some("parseable") => render_dependents_parseable(&trees, &render_opts),
        Some("json") => render_dependents_json(&trees, &render_opts),
        Some(other) => {
            return Err(napi::Error::from_reason(format!(
                r#"unknown dependents render format {other:?}; expected "tree", "parseable", or "json""#,
            )));
        }
    })
}

/// Refuse a caller-supplied tree nested deeper than the walk that produced
/// it could ever go. Deserialization and all three renderers recurse over
/// `dependents`, so an arbitrarily deep argument (a hand-built one, or a
/// tree from another tool) would otherwise exhaust the stack and take the
/// host process down with it.
///
/// The check itself is iterative for the same reason.
fn reject_over_deep_trees(trees: &serde_json::Value) -> napi::Result<()> {
    let mut stack: Vec<(&serde_json::Value, usize)> = vec![(trees, 0)];
    while let Some((value, depth)) = stack.pop() {
        if depth > MAX_WALK_DEPTH {
            return Err(napi::Error::from_reason(format!(
                "the trees argument nests dependents more than {MAX_WALK_DEPTH} levels deep",
            )));
        }
        match value {
            serde_json::Value::Array(items) => {
                stack.extend(items.iter().map(|item| (item, depth)));
            }
            serde_json::Value::Object(fields) => {
                if let Some(dependents) = fields.get("dependents") {
                    stack.push((dependents, depth + 1));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Deserialize each node's flat fields before recursing into its
/// `dependents` array so the generated `serde::Deserialize` visitor frame
/// does not remain on the stack across `MAX_WALK_DEPTH` levels.
fn deserialize_trees(trees: serde_json::Value) -> Result<Vec<DependentsTree>, serde_json::Error> {
    let serde_json::Value::Array(items) = trees else {
        return serde_json::from_value(trees);
    };
    let mut out = Vec::with_capacity(items.len());
    for mut item in items {
        let dependents = item
            .as_object_mut()
            .and_then(|obj| match obj.get("dependents") {
                Some(serde_json::Value::Array(_)) => obj.remove("dependents"),
                _ => None,
            });
        let mut tree: DependentsTree = serde_json::from_value(item)?;
        if let Some(serde_json::Value::Array(children)) = dependents {
            tree.dependents = deserialize_nodes(children)?;
        }
        out.push(tree);
    }
    Ok(out)
}

fn deserialize_nodes(
    children: Vec<serde_json::Value>,
) -> Result<Vec<DependentNode>, serde_json::Error> {
    let mut out = Vec::with_capacity(children.len());
    for mut value in children {
        let dependents = value
            .as_object_mut()
            .and_then(|obj| match obj.get("dependents") {
                Some(serde_json::Value::Array(_)) => obj.remove("dependents"),
                _ => None,
            });
        let mut node: DependentNode = serde_json::from_value(value)?;
        if let Some(serde_json::Value::Array(nested)) = dependents {
            node.dependents = Some(deserialize_nodes(nested)?);
        }
        out.push(node);
    }
    Ok(out)
}

fn build_trees(options: &DependentsOptions) -> napi::Result<Vec<DependentsTree>> {
    let lockfile_dir = PathBuf::from(&options.dir);
    let loaded = load_state(options, &lockfile_dir)?;
    let registries = registry_routes(options);

    // No lockfile: nothing is installed, so nothing depends on anything.
    let Some(env) = loaded.env(
        &lockfile_dir,
        virtual_store_dir_max_length(options),
        &registries,
        BTreeMap::new(),
        peer_edge_options(options),
    ) else {
        return Ok(Vec::new());
    };
    let lockfile = env.current_lockfile;
    let project_dirs = importer_dirs(options, lockfile, &lockfile_dir);
    let importer_info = read_importer_info(lockfile, &lockfile_dir);
    let root_ids = importer_root_ids(lockfile, &lockfile_dir, &project_dirs);
    let graph = build_dependency_graph(
        root_ids,
        &BuildGraphOptions {
            lockfile,
            include: included_dependencies(options),
            only_projects: false,
            peer_edges: peer_edge_options(options),
            bound_peer_edges: bound_peer_edges(options),
        },
    );
    let searcher =
        Searcher::from_queries(&options.packages).map_err(|report| report_to_napi_error(&report))?;

    Ok(build_dependents_tree(&BuildDependentsOptions {
        env: &env,
        graph: &graph,
        search: &searcher,
        importer_info: &importer_info,
        manifest_fields: options.manifest_fields.as_deref().unwrap_or_default(),
        dependency_specifiers: dependency_specifiers(options),
    }))
}

fn load_state(options: &DependentsOptions, lockfile_dir: &Path) -> napi::Result<LoadedState> {
    LoadedState::load(
        lockfile_dir,
        options.modules_dir.as_deref().map(Path::new),
        false,
        // `DependentsOptions` carries no branch lockfile settings.
        &WantedLockfileSelection::default(),
    )
    .map_err(|report| report_to_napi_error(&report))
}

fn dependency_specifiers(options: &DependentsOptions) -> DependencySpecifiers {
    if options.include_requires.unwrap_or(false) {
        DependencySpecifiers::All
    } else {
        DependencySpecifiers::Omit
    }
}

fn registry_routes(options: &DependentsOptions) -> BTreeMap<String, String> {
    match &options.registries {
        Some(registries) if !registries.is_empty() => registries
            .iter()
            .map(|(scope, url)| (scope.clone(), url.clone()))
            .collect(),
        _ => BTreeMap::from([("default".to_string(), pnpm_config::default_registry())]),
    }
}

fn virtual_store_dir_max_length(options: &DependentsOptions) -> usize {
    let max_length = options.virtual_store_dir_max_length
        .map(u64::from)
        .unwrap_or(DEFAULT_VIRTUAL_STORE_DIR_MAX_LENGTH);
    usize::try_from(max_length).unwrap_or(usize::MAX)
}

fn importer_dirs(
    options: &DependentsOptions,
    lockfile: &Lockfile,
    lockfile_dir: &Path,
) -> Vec<PathBuf> {
    if let Some(dirs) = &options.project_dirs {
        return dirs
            .iter()
            .map(|dir| resolve_project_dir(lockfile_dir, dir))
            .collect();
    }
    let excluded = create_matcher(options.exclude_project_patterns.as_deref().unwrap_or_default());
    lockfile.importers
        .keys()
        .filter(|importer_id| !excluded.matches(importer_id))
        .filter_map(|importer_id| safe_importer_dir(lockfile_dir, importer_id))
        .collect()
}

/// A key that cannot be safely joined (a malformed or hostile lockfile) is
/// never dereferenced; the raw key still names the importer in the output.
fn read_importer_info(lockfile: &Lockfile, lockfile_dir: &Path) -> HashMap<String, ImporterInfo> {
    lockfile.importers
        .keys()
        .map(|importer_id| {
            let manifest = safe_importer_dir(lockfile_dir, importer_id)
                .map(|importer_dir| read_project_manifest(&importer_dir))
                .unwrap_or_default();
            let name = manifest.name.unwrap_or_else(|| {
                if importer_id == "." {
                    "the root project".to_string()
                } else {
                    importer_id.clone()
                }
            });
            (
                importer_id.clone(),
                ImporterInfo { name, version: manifest.version.unwrap_or_default() },
            )
        })
        .collect()
}

fn included_dependencies(options: &DependentsOptions) -> IncludedDependencies {
    IncludedDependencies {
        dependencies: options.include_dependencies.unwrap_or(true),
        dev_dependencies: options.include_dev_dependencies.unwrap_or(true),
        optional_dependencies: options.include_optional_dependencies.unwrap_or(true),
    }
}

fn bound_peer_edges(options: &DependentsOptions) -> BoundPeerEdges {
    if options.exclude_peer_dependencies.unwrap_or(false) {
        BoundPeerEdges::Skip
    } else {
        BoundPeerEdges::Follow
    }
}

fn peer_edge_options(options: &DependentsOptions) -> PeerEdgeOptions {
    PeerEdgeOptions {
        resolve_peers_from_workspace_root: options
            .resolve_peers_from_workspace_root
            .unwrap_or(false),
    }
}

fn resolve_project_dir(lockfile_dir: &Path, dir: &str) -> PathBuf {
    let dir = Path::new(dir);
    if dir.is_absolute() { dir.to_path_buf() } else { lockfile_dir.join(dir) }
}

#[cfg(test)]
mod tests;
