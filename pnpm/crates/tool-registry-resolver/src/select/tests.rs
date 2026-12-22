use super::{
    Maturity,
    MissingReleaseTime,
    ReleaseAge,
    candidates,
    select,
};
use crate::{
    entry::{
        Entry,
        EntryError,
    },
    expression::ExpressionError,
};
use pnpm_github_releases::Release;
use pretty_assertions::assert_eq;

fn releases(tags: &[&str]) -> Vec<Release> {
    let items: Vec<_> = tags
        .iter()
        .map(|tag| {
            let (tag, prerelease) = tag
                .strip_suffix('*')
                .map(|tag| (tag, true))
                .unwrap_or((*tag, false));
            serde_json::json!({"tag_name": tag, "prerelease": prerelease})
        })
        .collect();
    serde_json::from_value(serde_json::Value::Array(items)).unwrap()
}

fn entry(fields: serde_json::Value) -> Entry {
    let serde_json::Value::Object(fields) = fields else {
        panic!("an entry is a map");
    };
    Entry::from_fields(fields)
}

fn selected(tags: &[&str], selector: &str) -> Option<String> {
    let releases = releases(tags);
    let found = candidates(&entry(serde_json::json!({})), &releases).unwrap();
    select(&found, selector).map(|candidate| candidate.release.tag.clone())
}

#[test]
fn a_range_selects_the_newest_version_in_it() {
    let tags = ["v2.0.0", "v1.10.0", "v1.9.0", "v1.2.0"];
    assert_eq!(selected(&tags, "^1.2.0"), Some("v1.10.0".to_string()));
    assert_eq!(selected(&tags, "1"), Some("v1.10.0".to_string()));
    assert_eq!(selected(&tags, "1.9.0"), Some("v1.9.0".to_string()));
    assert_eq!(selected(&tags, "^3"), None);
}

#[test]
fn a_range_compares_two_part_versions_with_a_zero_patch() {
    let releases = releases(&["v27.0", "v26.11-rc1", "v26.2", "v26.10", "v26.9.9"]);
    let found = candidates(&entry(serde_json::json!({})), &releases).unwrap();
    let candidate = select(&found, "26.x").unwrap();
    assert_eq!(candidate.release.tag, "v26.10");
    assert_eq!(candidate.version, "26.10");
    assert_eq!(select(&found, ">26.10.0 <27"), None);
    assert_eq!(select(&found, "26.2").unwrap().release.tag, "v26.2");
    assert_eq!(select(&found, "v26.11-rc1").unwrap().release.tag, "v26.11-rc1");
}

#[test]
fn an_exact_selector_breaks_a_tie_between_two_and_three_part_versions() {
    assert_eq!(selected(&["v1.2.3", "1.2.3"], "1.2.3").as_deref(), Some("1.2.3"));
    assert_eq!(selected(&["v26.1"], "26.1.0"), None);
    assert_eq!(selected(&["v26.1"], "=26.1.0"), None);
    assert_eq!(selected(&["v26.1.1"], "=26.1"), None);
    assert_eq!(selected(&["v26.1.1", "v26.1"], "26.1").as_deref(), Some("v26.1.1"));
    for selector in ["=26.1", "=v26.1", "= 26.1", "v26.1"] {
        assert_eq!(selected(&["v26.1.1", "v26.1"], selector).as_deref(), Some("v26.1"));
    }
    assert_eq!(selected(&["v26.1"], "^26.1.0").as_deref(), Some("v26.1"));
    for tags in [["v26.1", "v26.1.0"], ["v26.1.0", "v26.1"]] {
        assert_eq!(selected(&tags, "=26.1.0").as_deref(), Some("v26.1.0"));
        assert_eq!(selected(&tags, "26.1.0").as_deref(), Some("v26.1.0"));
        assert_eq!(selected(&tags, "26.1").as_deref(), Some("v26.1"));
        assert_eq!(selected(&tags, "v26.1").as_deref(), Some("v26.1"));
    }
}

#[test]
fn a_range_and_a_locked_version_choose_the_same_tag() {
    for tags in [["v26.1", "26.1"], ["26.1", "v26.1"]] {
        assert_eq!(selected(&tags, "26.x"), selected(&tags, "=26.1"));
        assert_eq!(selected(&tags, "v26.1").as_deref(), Some("v26.1"));
    }
}

#[test]
fn an_exact_update_keeps_the_stable_release_when_two_tags_share_a_version() {
    for tags in [["v26.1", "26.1*"], ["26.1*", "v26.1"]] {
        assert_eq!(selected(&tags, "latest").as_deref(), Some("v26.1"));
        assert_eq!(selected(&tags, "=26.1"), selected(&tags, "latest"));
        assert_eq!(selected(&tags, "26.x"), selected(&tags, "latest"));
    }
}

#[test]
fn a_range_prefers_a_stable_release_when_the_patch_is_omitted() {
    for selector in ["26.x", "~26.1.0", "26.1"] {
        assert_eq!(selected(&["v26.1.0*", "v26.1"], selector).as_deref(), Some("v26.1"));
        assert_eq!(selected(&["v26.1*", "v26.1.0"], selector).as_deref(), Some("v26.1.0"));
    }
}

#[test]
fn no_selector_is_the_newest_stable_version() {
    let tags = ["v3.0.0-rc.1", "v2.1.0*", "v1.5.0", "v2.0.0"];
    assert_eq!(selected(&tags, ""), Some("v2.0.0".to_string()));
    assert_eq!(selected(&tags, "latest"), Some("v2.0.0".to_string()));
    assert_eq!(selected(&tags, "3.0.0-rc.1"), Some("v3.0.0-rc.1".to_string()));
    assert_eq!(selected(&tags, "^2.0.0"), Some("v2.1.0".to_string()));
}

#[test]
fn a_tag_that_is_not_a_version_is_selected_by_name() {
    let tags = ["r36", "r35", "2026-01-02"];
    assert_eq!(selected(&tags, "r35"), Some("r35".to_string()));
    assert_eq!(selected(&tags, "2026-01-02"), Some("2026-01-02".to_string()));
    assert_eq!(selected(&tags, ""), Some("r36".to_string()));
    assert_eq!(selected(&tags, "r1"), None);
}

#[test]
fn only_tags_of_the_tool_are_candidates() {
    let releases =
        releases(&["cli-v2.0.0", "lib-v9.0.0", "cli-v1.0.0-nightly", "cli-v1.0.0", "cli-a/b"]);
    let tool = entry(serde_json::json!({
        "version_prefix": "cli-",
        "version_filter": r#"not (Version contains "nightly")"#,
    }));
    let found = candidates(&tool, &releases).unwrap();
    let versions: Vec<_> = found
        .iter()
        .map(|candidate| candidate.version.as_str())
        .collect();
    assert_eq!(versions, ["2.0.0", "1.0.0"]);
    assert_eq!(
        select(&found, "1").map(|candidate| candidate.release.tag.as_str()),
        Some("cli-v1.0.0"),
    );
}

#[test]
fn a_draft_is_never_a_candidate() {
    let releases: Vec<Release> =
        serde_json::from_str(r#"[{"tag_name": "v2.0.0", "draft": true}, {"tag_name": "v1.0.0"}]"#)
            .unwrap();
    let found = candidates(&entry(serde_json::json!({})), &releases).unwrap();
    assert_eq!(found.len(), 1);
}

#[test]
fn a_filter_that_cannot_be_read_is_an_error() {
    let releases = releases(&["v1.0.0"]);
    let tool = entry(serde_json::json!({"version_filter": "Version > 3"}));
    assert_eq!(
        candidates(&tool, &releases),
        Err(EntryError::Constraint(ExpressionError::Unsupported("Version > 3".to_string()))),
    );
}

/// The shape of an entry whose releases changed their tag scheme: the
/// entry's own constraint is `false`, and each scheme is an override.
#[test]
fn a_tag_under_the_prefix_of_a_version_override_is_a_candidate() {
    let releases = releases(&["@acme/tool@2.1.0", "@acme/tool@2.0.1", "cli/v1.9.0", "lsp/v3.0.0"]);
    let tool = entry(serde_json::json!({
        "version_constraint": "false",
        "version_overrides": [
            {"version_constraint": r#"Version == "@acme/tool@2.0.1""#, "no_asset": true},
            {"version_constraint": r#"semver("< 2.0.0")"#, "version_prefix": "cli/v"},
            {"version_constraint": "true", "version_prefix": "@acme/tool@"},
        ],
    }));
    let found = candidates(&tool, &releases).unwrap();
    let versions: Vec<_> = found
        .iter()
        .map(|candidate| candidate.version.as_str())
        .collect();
    assert_eq!(versions, ["2.1.0", "1.9.0"]);
    assert_eq!(
        select(&found, "^1").map(|candidate| candidate.release.tag.as_str()),
        Some("cli/v1.9.0"),
    );
}

#[test]
fn a_name_selects_the_tag_before_the_version() {
    let releases = releases(&["preview-vr35", "vr35", "r35"]);
    let found = candidates(&entry(serde_json::json!({})), &releases).unwrap();
    assert_eq!(select(&found, "r35").map(|candidate| candidate.release.tag.as_str()), Some("r35"));
}

#[test]
fn a_release_newer_than_the_cutoff_is_not_published_by_it() {
    let releases: Vec<Release> = serde_json::from_str(
        r#"[{"tag_name": "v2.0.0", "published_at": "2026-02-01T00:00:00Z"}, {"tag_name": "v1.0.0"}]"#,
    )
    .unwrap();
    let found = candidates(&entry(serde_json::json!({})), &releases).unwrap();
    let cutoff = "2026-01-01T00:00:00Z".parse().unwrap();
    let allow = ReleaseAge::PublishedBy { cutoff, missing_time: MissingReleaseTime::Allow };
    let reject = ReleaseAge::PublishedBy { cutoff, missing_time: MissingReleaseTime::Reject };
    assert_eq!(found[0].maturity(allow), Maturity::TooNew);
    assert!(!found[0].is_allowed_by(allow));
    assert!(found[0].is_allowed_by(ReleaseAge::Any));
    assert_eq!(found[1].maturity(allow), Maturity::Mature);
    assert!(found[1].is_allowed_by(allow));
    assert_eq!(found[1].maturity(reject), Maturity::Undated);
    assert!(!found[1].is_allowed_by(reject));
    assert!(found[1].is_allowed_by(ReleaseAge::Any));
}
