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
        "The tool {alias} of project {project} needs peer dependencies from the project: {alias}@{version}"
    )]
    #[diagnostic(
        code(ERR_PNPM_TOOL_NEEDS_PEERS),
        help(
            "pnpm installs a tool apart from the project, so the tool's peer dependencies have to come from its own dependencies. Remove dependenciesMeta.{alias}.tool to install it as a regular dependency."
        )
    )]
    NeedsPeers {
        #[error(not(source))]
        alias: String,
        project: String,
        version: String,
    },
}

/// Fail on the first importer of `lockfile` with a tool that is not a
/// development dependency, or whose snapshot takes peers from the project.
pub(super) fn check_tools(lockfile: &Lockfile) -> Result<(), ToolError> {
    for (project, importer) in &lockfile.importers {
        check_marked_tools_are_dev_dependencies(project, importer)?;
        check_tools_need_no_peers(project, importer)?;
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
            .find(|(alias, spec)| importer.is_tool(DependencyGroup::Dev, alias, spec));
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

/// A snapshot key carries a peer group for each peer resolved from outside
/// the package's own dependencies.
fn check_tools_need_no_peers(project: &str, importer: &ProjectSnapshot) -> Result<(), ToolError> {
    let needs_peers = importer
        .tools()
        .find(|(_, spec)| {
            spec.version
                .ver_peer()
                .is_some_and(|version| version.peer().len() > version.patch_group().len())
        });
    match needs_peers {
        Some((alias, spec)) => Err(ToolError::NeedsPeers {
            alias: alias.to_string(),
            project: project.to_string(),
            version: spec.version.to_string(),
        }),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests;
