use crate::direct_dependency_filter::{
    DirectDependencyFilter,
    DirectDependencyRule,
};
use pnpm_lockfile::Lockfile;
use pnpm_package_manifest::DependencyGroup;
use std::{
    path::Path,
    sync::Arc,
};

const ROOT: &str = "/workspace";

const LOCKFILE: &str = "\
lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      left-pad:
        specifier: ^1.0.0
        version: 1.3.0
    devDependencies:
      eslint:
        specifier: ^9.0.0
        version: 9.0.0
      '@types/node':
        specifier: ^22.0.0
        version: 22.0.0
    optionalDependencies:
      fsevents:
        specifier: ^2.0.0
        version: 2.3.3
  packages/app:
    dependencies:
      left-pad:
        specifier: ^1.0.0
        version: 1.3.0
";

fn direct_dependencies(lockfile: &Lockfile, importer_id: &str) -> Vec<String> {
    let importer = &lockfile.importers[importer_id];
    let mut names: Vec<String> = importer
        .dependencies_by_groups([
            DependencyGroup::Prod,
            DependencyGroup::Dev,
            DependencyGroup::Optional,
        ])
        .map(|(name, _)| name.to_string())
        .collect();
    names.sort();
    names
}

fn rule(name_pattern: Option<&str>, group: Option<DependencyGroup>) -> DirectDependencyRule {
    let selector = format!(".>{}", name_pattern.unwrap_or_default());
    DirectDependencyRule::new(Arc::from(selector), name_pattern, group)
}

fn narrow(rules: Vec<DirectDependencyRule>) -> Lockfile {
    let lockfile = serde_saphyr::from_str::<Lockfile>(LOCKFILE).unwrap();
    let mut filter = DirectDependencyFilter::default();
    filter.restrict(Path::new(ROOT).to_path_buf(), rules);
    filter
        .narrow(&lockfile, Path::new(ROOT))
        .expect("every rule matches")
}

#[test]
fn keeps_the_dependencies_a_rule_matches() {
    let narrowed = narrow(vec![
        rule(Some("eslint"), None),
        rule(Some("@types/*"), Some(DependencyGroup::Dev)),
    ]);
    assert_eq!(direct_dependencies(&narrowed, "."), ["@types/node", "eslint"]);
}

#[test]
fn a_group_rule_keeps_that_group() {
    let narrowed = narrow(vec![rule(None, Some(DependencyGroup::Prod))]);
    assert_eq!(direct_dependencies(&narrowed, "."), ["left-pad"]);
}

#[test]
fn a_rule_that_matches_nothing_is_an_error() {
    let lockfile = serde_saphyr::from_str::<Lockfile>(LOCKFILE).unwrap();
    let mut filter = DirectDependencyFilter::default();
    filter.restrict(
        Path::new(ROOT).to_path_buf(),
        vec![
            rule(Some("eslint"), None),
            DirectDependencyRule::new(
                Arc::from(".>eslint:prod"),
                Some("eslint"),
                Some(DependencyGroup::Prod),
            ),
        ],
    );
    let Err(error) = filter.narrow(&lockfile, Path::new(ROOT)) else { panic!("expected an error") };
    assert_eq!(error.selector, ".>eslint:prod");
}

#[test]
fn an_importer_without_rules_keeps_everything() {
    let narrowed = narrow(vec![]);
    assert!(direct_dependencies(&narrowed, ".").is_empty());
    assert_eq!(direct_dependencies(&narrowed, "packages/app"), ["left-pad"]);
}

#[test]
fn a_rule_is_checked_even_where_everything_is_kept() {
    let lockfile = serde_saphyr::from_str::<Lockfile>(LOCKFILE).unwrap();
    let mut filter = DirectDependencyFilter::default();
    filter.restrict(
        Path::new(ROOT).to_path_buf(),
        vec![rule(Some("left-pad"), None), DirectDependencyRule::every()],
    );
    let narrowed = filter
        .narrow(&lockfile, Path::new(ROOT))
        .expect("left-pad matches");
    assert_eq!(
        direct_dependencies(&narrowed, "."),
        ["@types/node", "eslint", "fsevents", "left-pad"],
    );

    filter.restrict(Path::new(ROOT).to_path_buf(), vec![rule(Some("missing"), None)]);
    let Err(error) = filter.narrow(&lockfile, Path::new(ROOT)) else { panic!("expected an error") };
    assert_eq!(error.selector, ".>missing");
}
