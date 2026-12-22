use super::super::StalenessReason;
use crate::{
    DeclaredRegistryPrefixes,
    Lockfile,
    RegistryContext,
    check_lockfile_registry_keys,
    check_lockfile_registry_routes,
};
use pretty_assertions::assert_eq;
use std::collections::{
    BTreeMap,
    HashMap,
};
use text_block_macros::text_block;

const INTEGRITY: &str = "sha512-gf6ZldcfCDyNXPRiW3lQjEP1Z9rrUM/4Cn7BZbv3SdTA82zxWRP8OmLwvGR974uuENhGCFgFdN11z3n1Ofpprg==";

/// `@work/foo` is keyed plainly, `bar` by the `work` prefix.
fn lockfile() -> Lockfile {
    serde_saphyr::from_str(&format!(
        text_block! {
            "lockfileVersion: '9.0'"
            "importers:"
            "  .:"
            "    dependencies:"
            "      '@work/foo':"
            "        specifier: ^1.0.0"
            "        version: 1.0.0"
            "      bar:"
            "        specifier: work:1.0.0"
            "        version: work:1.0.0"
            "packages:"
            "  '@work/foo@1.0.0':"
            "    resolution: {{integrity: {INTEGRITY}}}"
            "  'bar@work:1.0.0':"
            "    resolution: {{integrity: {INTEGRITY}}}"
            "snapshots:"
            "  '@work/foo@1.0.0': {{}}"
            "  'bar@work:1.0.0': {{}}"
        },
        INTEGRITY = INTEGRITY,
    ))
    .expect("parse lockfile")
}

/// The `@work` scope routes to the registry the declared prefixes name.
fn context(declared: &[(&str, &str)]) -> RegistryContext {
    RegistryContext {
        registries: HashMap::from([
            ("default".to_string(), "https://registry.npmjs.org/".to_string()),
            ("@work".to_string(), "https://npm.example.com/".to_string()),
        ]),
        registries_by_prefix: declared
            .iter()
            .map(|(prefix, registry)| ((*prefix).to_string(), (*registry).to_string()))
            .collect(),
        declared_prefixes: DeclaredRegistryPrefixes::new(
            declared.iter().copied(),
            "https://registry.npmjs.org/",
        ),
        registry_options_by_url: BTreeMap::default(),
        locked_registries: None,
    }
}

/// [`context`] with the routes the lockfile was resolved under.
fn context_locked(locked: &[(&str, &str)]) -> RegistryContext {
    context(&[])
        .with_locked_registries(Some(
            locked
                .iter()
                .map(|(route, registry)| ((*route).to_string(), (*registry).to_string()))
                .collect(),
        ))
}

#[test]
fn keys_are_current_when_no_prefix_is_declared() {
    assert_eq!(check_lockfile_registry_keys(&lockfile(), &context(&[])), Ok(()));
}

#[test]
fn a_plain_key_of_a_registry_with_a_declared_prefix_is_outdated() {
    assert_eq!(
        check_lockfile_registry_keys(
            &lockfile(),
            &context(&[("work", "https://npm.example.com/")]),
        ),
        Err(StalenessReason::OutdatedRegistryKey {
            key: "@work/foo@1.0.0".to_string(),
            current: "@work/foo@work:1.0.0".to_string(),
        }),
    );
}

#[test]
fn the_smallest_outdated_key_is_reported() {
    // `alpha` also names the registry, so `bar@work:1.0.0` is outdated too;
    // `@work/foo@1.0.0` sorts first.
    let context =
        context(&[("work", "https://npm.example.com/"), ("alpha", "https://npm.example.com/")]);
    assert_eq!(
        check_lockfile_registry_keys(&lockfile(), &context),
        Err(StalenessReason::OutdatedRegistryKey {
            key: "@work/foo@1.0.0".to_string(),
            current: "@work/foo@alpha:1.0.0".to_string(),
        }),
    );
}

/// <https://github.com/pnpm/pnpm/issues/17575>
#[test]
fn a_key_qualified_by_an_alias_of_the_default_registry_is_outdated_with_no_declared_prefix() {
    let lockfile: Lockfile = serde_saphyr::from_str(&format!(
        text_block! {
            "lockfileVersion: '9.0'"
            "packages:"
            "  'baz@npmjs:1.0.0':"
            "    resolution: {{integrity: {INTEGRITY}}}"
        },
        INTEGRITY = INTEGRITY,
    ))
    .expect("parse lockfile");
    let mut context = context(&[]);
    context.registries_by_prefix.insert(
        "npmjs".to_string(),
        "https://registry.npmjs.org/".to_string(),
    );
    assert_eq!(
        check_lockfile_registry_keys(&lockfile, &context),
        Err(StalenessReason::OutdatedRegistryKey {
            key: "baz@npmjs:1.0.0".to_string(),
            current: "baz@1.0.0".to_string(),
        }),
    );
}

#[test]
fn routes_are_current_without_a_record_of_the_locked_ones() {
    assert_eq!(check_lockfile_registry_routes(&lockfile(), &context(&[])), Ok(()));
}

#[test]
fn routes_are_current_when_the_locked_ones_name_the_same_registries() {
    let context = context_locked(&[
        ("default", "https://REGISTRY.npmjs.org"),
        ("@work", "https://npm.example.com"),
    ]);
    assert_eq!(check_lockfile_registry_routes(&lockfile(), &context), Ok(()));
}

#[test]
fn a_plain_key_of_a_scope_routed_elsewhere_is_moved() {
    let context = context_locked(&[
        ("default", "https://registry.npmjs.org/"),
        ("@work", "https://old.example.com/"),
    ]);
    assert_eq!(
        check_lockfile_registry_routes(&lockfile(), &context),
        Err(StalenessReason::MovedRegistryRoute {
            key: "@work/foo@1.0.0".to_string(),
            from: "https://old.example.com/".to_string(),
            to: "https://npm.example.com/".to_string(),
        }),
    );
}

/// `bar@work:1.0.0` names its registry, so moving the default registry
/// moves no key of this lockfile.
#[test]
fn a_qualified_key_does_not_move_with_the_default_registry() {
    let context = context_locked(&[
        ("default", "https://old.example.com/"),
        ("@work", "https://npm.example.com/"),
    ]);
    assert_eq!(check_lockfile_registry_routes(&lockfile(), &context), Ok(()));
}
