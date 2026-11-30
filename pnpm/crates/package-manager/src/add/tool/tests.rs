use super::tool_dependency_groups;
use crate::AddError;
use pnpm_package_manifest::DependencyGroup;
use pretty_assertions::assert_eq;

#[test]
fn a_tool_goes_to_dev_dependencies_and_nowhere_else() {
    assert_eq!(tool_dependency_groups(None, "gh").unwrap(), [DependencyGroup::Dev]);
    assert_eq!(
        tool_dependency_groups(Some(&[DependencyGroup::Dev]), "gh").unwrap(),
        [DependencyGroup::Dev],
    );
    for requested in [
        &[DependencyGroup::Prod][..],
        &[DependencyGroup::Optional],
        &[DependencyGroup::Peer],
        &[DependencyGroup::Dev, DependencyGroup::Peer],
    ] {
        assert!(matches!(
            tool_dependency_groups(Some(requested), "gh"),
            Err(AddError::ToolOutsideDevDependencies { name }) if name == "gh",
        ));
    }
}
