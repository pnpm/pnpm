//! The checks a resolved lockfile's tools must pass.

use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_lockfile::{
    Lockfile,
    ProjectSnapshot,
};
use pnpm_package_manifest::DependencyGroup;

/// A tool the resolution cannot install apart from its project.
#[derive(Debug, Display, Error, Diagnostic)]
pub enum ToolError {
    #[display(
        "dependenciesMeta of project {project} marks {alias} as a tool, which is listed in {field}"
    )]
    #[diagnostic(
        code(ERR_PNPM_TOOL_OUTSIDE_DEV_DEPENDENCIES),
        help("A tool can only be listed in devDependencies.")
    )]
    OutsideDevDependencies {
        #[error(not(source))]
        alias: String,
        project: String,
        field: &'static str,
    },

    #[display(
        "The tool {alias} of project {project} takes its peer dependency {peer} from the project"
    )]
    #[diagnostic(
        code(ERR_PNPM_TOOL_NEEDS_PEERS),
        help(
            "pnpm installs a tool apart from the project, so the project cannot provide its peer dependencies. Remove dependenciesMeta.{alias}.tool to install it as a regular dependency."
        )
    )]
    NeedsPeers {
        #[error(not(source))]
        alias: String,
        project: String,
        peer: String,
    },

    #[display("The tool {alias} of project {project} is linked from a directory")]
    #[diagnostic(
        code(ERR_PNPM_TOOL_IS_LINKED),
        help(
            "A tool is installed from a package. Remove dependenciesMeta.{alias}.tool to link the directory as a regular dependency."
        )
    )]
    Linked {
        #[error(not(source))]
        alias: String,
        project: String,
    },

    #[display("The tool {alias} of project {project} is a peer dependency of {dependent}")]
    #[diagnostic(
        code(ERR_PNPM_TOOL_IS_PEER),
        help(
            "A package that other packages of the project take as a peer dependency cannot be a tool. Remove dependenciesMeta.{alias}.tool to install it as a regular dependency."
        )
    )]
    IsPeer {
        #[error(not(source))]
        alias: String,
        project: String,
        dependent: String,
    },
}

/// Fail on the first importer of `lockfile` with a tool that is not a
/// development dependency, is linked, takes a peer from the project, or is
/// marked in `dependenciesMeta` and taken as a peer by another package of the
/// project. `root_peers` is
/// `resolvePeersFromWorkspaceRoot`, under which the workspace root's direct
/// dependencies provide peers to every project.
pub(super) fn check_tools(lockfile: &Lockfile, root_peers: bool) -> Result<(), ToolError> {
    let root = lockfile.importers.get(Lockfile::ROOT_IMPORTER_KEY).filter(|_| root_peers);
    let graph = peers::PeerGraph::new(lockfile);
    for (id, importer) in &lockfile.importers {
        check_marked_tools_are_dev_dependencies(id, importer)?;
        check_marked_tools_are_not_linked(id, importer)?;
        let Some(graph) = graph.as_ref() else { continue };
        let project = peers::Project {
            id,
            importer,
            root: root.filter(|_| id != Lockfile::ROOT_IMPORTER_KEY),
            graph,
        };
        project.check_tools_take_no_peers()?;
        project.check_tools_are_no_peers()?;
    }
    Ok(())
}

fn check_marked_tools_are_dev_dependencies(
    project: &str,
    importer: &ProjectSnapshot,
) -> Result<(), ToolError> {
    let fields = [
        (DependencyGroup::Prod, "dependencies"),
        (DependencyGroup::Optional, "optionalDependencies"),
    ];
    for (group, field) in fields {
        let marked = importer
            .get_map_by_group(group)
            .into_iter()
            .flatten()
            .find(|(alias, _)| importer.marks_tool(alias));
        if let Some((alias, _)) = marked {
            return Err(ToolError::OutsideDevDependencies {
                alias: alias.to_string(),
                project: project.to_string(),
                field,
            });
        }
    }
    Ok(())
}

fn check_marked_tools_are_not_linked(
    project: &str,
    importer: &ProjectSnapshot,
) -> Result<(), ToolError> {
    let linked = importer
        .dependencies_by_groups([DependencyGroup::Dev])
        .find(|(alias, spec)| {
            importer.marks_tool(alias)
                && matches!(spec.version, pnpm_lockfile::ImporterDepVersion::Link(_))
        });
    match linked {
        Some((alias, _)) => {
            Err(ToolError::Linked { alias: alias.to_string(), project: project.to_string() })
        }
        None => Ok(()),
    }
}

mod peers;

#[cfg(test)]
mod tests;
