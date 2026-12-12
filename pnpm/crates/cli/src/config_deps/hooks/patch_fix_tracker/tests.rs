use super::PatchFixHookTracker;

#[test]
fn cleared_fixes_survive_subsequent_hook_omitting_fixes_on_same_path() {
    let initial = serde_json::json!({
        "patchedDependencies": {
            "lodash@4.17.20": "patches/lodash.patch"
        }
    });
    let mut tracker = PatchFixHookTracker::new(&initial);

    let after_hook_1 = serde_json::json!({
        "patchedDependencies": {
            "lodash@4.17.20": {
                "path": "patches/lodash.patch",
                "fixes": []
            }
        }
    });
    tracker.observe(&after_hook_1);

    let mut after_hook_2 = serde_json::json!({
        "patchedDependencies": {
            "unused": "ignore",
            "rules": {
                "lodash@4.17.20": "patches/lodash.patch"
            }
        }
    });
    tracker.observe(&after_hook_2);
    tracker.apply_cleared(&mut after_hook_2);

    assert_eq!(
        after_hook_2["patchedDependencies"]["rules"]["lodash@4.17.20"],
        serde_json::json!({
            "path": "patches/lodash.patch",
            "fixes": []
        }),
    );
}

#[test]
fn cleared_fixes_overwrite_explicit_null_and_handle_package_named_rules() {
    let initial = serde_json::json!({
        "patchedDependencies": {
            "rules": "patches/rules.patch",
            "foo": "patches/foo.patch"
        }
    });
    let mut tracker = PatchFixHookTracker::new(&initial);

    let after_hook_1 = serde_json::json!({
        "patchedDependencies": {
            "rules": {
                "path": "patches/rules.patch",
                "fixes": []
            },
            "foo": {
                "path": "patches/foo.patch",
                "fixes": []
            }
        }
    });
    tracker.observe(&after_hook_1);

    let mut after_hook_2 = serde_json::json!({
        "patchedDependencies": {
            "rules": "patches/rules.patch",
            "foo": {
                "path": "patches/foo.patch",
                "fixes": null
            }
        }
    });
    tracker.observe(&after_hook_2);
    tracker.apply_cleared(&mut after_hook_2);

    assert_eq!(
        after_hook_2["patchedDependencies"]["rules"],
        serde_json::json!({
            "path": "patches/rules.patch",
            "fixes": []
        }),
    );
    assert_eq!(
        after_hook_2["patchedDependencies"]["foo"],
        serde_json::json!({
            "path": "patches/foo.patch",
            "fixes": []
        }),
    );
}

#[test]
fn cleared_fixes_survive_section_containing_package_named_path() {
    let initial = serde_json::json!({
        "patchedDependencies": {
            "lodash@4.17.20": "patches/lodash.patch"
        }
    });
    let mut tracker = PatchFixHookTracker::new(&initial);

    let after_hook_1 = serde_json::json!({
        "patchedDependencies": {
            "lodash@4.17.20": {
                "path": "patches/lodash.patch",
                "fixes": []
            }
        }
    });
    tracker.observe(&after_hook_1);

    let mut after_hook_2 = serde_json::json!({
        "patchedDependencies": {
            "rules": {
                "path": "patches/path.patch",
                "lodash@4.17.20": "patches/lodash.patch"
            }
        }
    });
    tracker.observe(&after_hook_2);
    tracker.apply_cleared(&mut after_hook_2);

    assert_eq!(
        after_hook_2["patchedDependencies"]["rules"]["lodash@4.17.20"],
        serde_json::json!({
            "path": "patches/lodash.patch",
            "fixes": []
        }),
    );
}

#[test]
fn cleared_fixes_preserve_string_entry_for_package_named_unused() {
    let initial = serde_json::json!({
        "patchedDependencies": {
            "unused": "patches/unused.patch"
        }
    });
    let mut tracker = PatchFixHookTracker::new(&initial);

    let after_hook_1 = serde_json::json!({
        "patchedDependencies": {
            "unused": {
                "path": "patches/unused.patch",
                "fixes": []
            }
        }
    });
    tracker.observe(&after_hook_1);

    let mut after_hook_2 = serde_json::json!({
        "patchedDependencies": {
            "unused": "patches/unused.patch"
        }
    });
    tracker.observe(&after_hook_2);
    tracker.apply_cleared(&mut after_hook_2);

    assert_eq!(
        after_hook_2["patchedDependencies"]["unused"],
        serde_json::json!({
            "path": "patches/unused.patch",
            "fixes": []
        }),
    );
}
