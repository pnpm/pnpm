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
