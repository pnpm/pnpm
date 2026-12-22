use crate::{
    group::{
        PatchInput,
        group_patched_dependencies,
    },
    verify::{
        UnusedPatchError,
        UnusedPatches,
        all_patch_keys,
        verify_patches,
    },
};
use pretty_assertions::assert_eq;
use std::collections::HashSet;

const ZERO_HASH: &str = "00000000000000000000000000000000";

fn input(hash: &str) -> PatchInput {
    PatchInput { hash: hash.to_string(), patch_file_path: None }
}

fn entries(keys: &[&str]) -> Vec<(String, PatchInput)> {
    keys.iter()
        .map(|key| (key.to_string(), input(ZERO_HASH)))
        .collect()
}

#[test]
fn all_keys_yields_every_configured_key() {
    let groups = group_patched_dependencies(entries(&[
        "foo@1.0.0",
        "foo@^2.0.0",
        "foo",
        "bar@3.0.0",
        "baz",
    ]))
    .unwrap();

    let keys: Vec<&str> = all_patch_keys(groups.values()).collect();
    assert_eq!(keys, vec!["bar@3.0.0", "baz", "foo@1.0.0", "foo@^2.0.0", "foo"]);
}

#[test]
fn no_unused_patches_returns_ok_none() {
    let groups = group_patched_dependencies(entries(&["foo@1.0.0", "bar"])).unwrap();
    let applied: HashSet<String> = ["foo@1.0.0", "bar"]
        .iter()
        .map(std::string::ToString::to_string)
        .collect();
    assert_eq!(verify_patches(groups.values(), &applied, false).unwrap(), None);
}

#[test]
fn unused_patches_with_allow_returns_warning_payload() {
    let groups = group_patched_dependencies(entries(&["foo@1.0.0", "bar"])).unwrap();
    let applied: HashSet<String> =
        std::iter::once(&"foo@1.0.0").map(std::string::ToString::to_string).collect();
    let result = verify_patches(groups.values(), &applied, true).unwrap();
    assert_eq!(result, Some(UnusedPatches { unused_patches: vec!["bar".to_string()] }));
}

#[test]
fn unused_patches_without_allow_returns_err() {
    let groups = group_patched_dependencies(entries(&["foo@1.0.0", "bar"])).unwrap();
    let applied: HashSet<String> =
        std::iter::once(&"foo@1.0.0").map(std::string::ToString::to_string).collect();
    let err: UnusedPatchError = verify_patches(groups.values(), &applied, false).unwrap_err();
    assert_eq!(err.unused_patches, vec!["bar".to_string()]);
}

#[test]
fn verify_patches_with_policies_respects_per_key_policies() {
    use crate::verify::{
        UnusedPatchPolicy,
        UnusedPatchReport,
        verify_patches_with_policies,
    };
    use std::collections::HashMap;

    let groups = group_patched_dependencies(entries(&[
        "foo@1.0.0",
        "ignored-pkg",
        "warned-pkg",
        "pruned-pkg",
    ]))
    .unwrap();
    let applied: HashSet<String> =
        std::iter::once(&"foo@1.0.0").map(std::string::ToString::to_string).collect();
    let policies = HashMap::from([
        ("ignored-pkg".to_string(), UnusedPatchPolicy::Ignore),
        ("warned-pkg".to_string(), UnusedPatchPolicy::Warn),
        ("pruned-pkg".to_string(), UnusedPatchPolicy::Prune),
    ]);

    let report = verify_patches_with_policies(
        groups.values(),
        &applied,
        UnusedPatchPolicy::Error,
        &policies,
    )
    .unwrap();
    assert_eq!(
        report,
        UnusedPatchReport {
            warning: Some(UnusedPatches { unused_patches: vec!["warned-pkg".to_string()] }),
            prune: vec!["pruned-pkg".to_string()],
        },
    );

    let only_ignored = group_patched_dependencies(entries(&["foo@1.0.0", "ignored-pkg"])).unwrap();
    let none = verify_patches_with_policies(
        only_ignored.values(),
        &applied,
        UnusedPatchPolicy::Error,
        &policies,
    )
    .unwrap();
    assert_eq!(none, UnusedPatchReport::default());
}
