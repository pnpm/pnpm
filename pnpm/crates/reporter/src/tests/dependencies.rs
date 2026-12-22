use crate::{
    Envelope,
    LogEvent,
    LogLevel,
    PeerDependencyIssuesLog,
    SkippedOptionalDependencyLog,
    SkippedOptionalPackage,
    SkippedOptionalReason,
    UnusedOverrideLog,
};
use pipe_trait::Pipe;
use pretty_assertions::assert_eq;
use serde_json::Value;

#[test]
fn install_check_matches_the_package_installability_warning() {
    let event = LogEvent::InstallCheck(crate::InstallCheckLog {
        level: LogLevel::Warn,
        message: "Unsupported engine for foo@1.0.0".to_string(),
        prefix: "/projects/x".to_string(),
        unsupported: Some(crate::UnsupportedPackage::Engine {
            pkg_id: "foo@1.0.0".to_string(),
            wanted: crate::EngineVersions { node: Some(">=99".to_string()), pnpm: None },
            current: crate::EngineVersions { node: Some("20.10.0".to_string()), pnpm: None },
        }),
    });
    assert_eq!(
        serde_json::to_value(&event).unwrap(),
        serde_json::json!({
            "name": "pnpm:install-check",
            "level": "warn",
            "message": "Unsupported engine for foo@1.0.0",
            "prefix": "/projects/x",
            "code": "ERR_PNPM_UNSUPPORTED_ENGINE",
            "pkgId": "foo@1.0.0",
            "wanted": { "node": ">=99" },
            "current": { "node": "20.10.0" },
        }),
    );
}

#[test]
fn install_check_names_the_wanted_platform() {
    let event = LogEvent::InstallCheck(crate::InstallCheckLog {
        level: LogLevel::Warn,
        message: "Unsupported platform for fsevents@2.3.3".to_string(),
        prefix: "/projects/x".to_string(),
        unsupported: Some(crate::UnsupportedPackage::Platform {
            pkg_id: "fsevents@2.3.3".to_string(),
            wanted: crate::WantedPlatform {
                os: Some(vec!["darwin".to_string()]),
                ..Default::default()
            },
        }),
    });
    assert_eq!(
        serde_json::to_value(&event).unwrap(),
        serde_json::json!({
            "name": "pnpm:install-check",
            "level": "warn",
            "message": "Unsupported platform for fsevents@2.3.3",
            "prefix": "/projects/x",
            "code": "ERR_PNPM_UNSUPPORTED_PLATFORM",
            "pkgId": "fsevents@2.3.3",
            "wanted": { "os": ["darwin"] },
        }),
    );
}

#[test]
fn install_check_without_a_failed_check_has_only_the_message() {
    let event = LogEvent::InstallCheck(crate::InstallCheckLog {
        level: LogLevel::Warn,
        message: "invalid".to_string(),
        prefix: "/projects/x".to_string(),
        unsupported: None,
    });
    assert_eq!(
        serde_json::to_value(&event).unwrap(),
        serde_json::json!({
            "name": "pnpm:install-check",
            "level": "warn",
            "message": "invalid",
            "prefix": "/projects/x",
        }),
    );
}

/// `pnpm:skipped-optional-dependency` matches pnpm's wire shape:
/// top-level `details`, `package: { id, name, version }`, `prefix`,
/// and `reason` (`snake_case`).
#[test]
fn skipped_optional_dependency_event_matches_pnpm_wire_shape() {
    let event = LogEvent::SkippedOptionalDependency(SkippedOptionalDependencyLog {
        level: LogLevel::Debug,
        details: Some("build failed: exit code 1".to_string()),
        package: SkippedOptionalPackage::Installed {
            id: "/foo/1.0.0".to_string(),
            name: "foo".to_string(),
            version: "1.0.0".to_string(),
        },
        parents: None,
        prefix: "/projects/x".to_string(),
        reason: SkippedOptionalReason::BuildFailure,
    });
    let envelope = Envelope { time: 1_700_000_000_000, hostname: "host", pid: 4242, event: &event };
    let json: Value = envelope
        .pipe_ref(serde_json::to_string)
        .expect("serialize envelope")
        .pipe_as_ref(serde_json::from_str)
        .expect("parse JSON");
    dbg!(&json);
    assert_eq!(json["name"], "pnpm:skipped-optional-dependency");
    assert_eq!(json["level"], "debug");
    assert_eq!(json["reason"], "build_failure");
    assert_eq!(json["details"], "build failed: exit code 1");
    assert_eq!(json["prefix"], "/projects/x");
    assert_eq!(json["package"]["id"], "/foo/1.0.0");
    assert_eq!(json["package"]["name"], "foo");
    assert_eq!(json["package"]["version"], "1.0.0");
    assert!(json.get("parents").is_none(), "non-resolver emits carry no parents, got {json:?}");
}

/// `details` is optional upstream and must be omitted from the wire
/// when absent (`skip_serializing_if = "Option::is_none"`).
#[test]
fn skipped_optional_omits_absent_details() {
    let event = LogEvent::SkippedOptionalDependency(SkippedOptionalDependencyLog {
        level: LogLevel::Debug,
        details: None,
        package: SkippedOptionalPackage::Installed {
            id: "/bar/2.0.0".to_string(),
            name: "bar".to_string(),
            version: "2.0.0".to_string(),
        },
        parents: None,
        prefix: "/projects/y".to_string(),
        reason: SkippedOptionalReason::BuildFailure,
    });
    let envelope = Envelope { time: 1_700_000_000_000, hostname: "host", pid: 4242, event: &event };
    let json: Value = envelope
        .pipe_ref(serde_json::to_string)
        .expect("serialize envelope")
        .pipe_as_ref(serde_json::from_str)
        .expect("parse JSON");
    assert!(json.get("details").is_none(), "details must be omitted when absent, got {json:?}");
}

/// Every reason variant serializes as the `snake_case` strings
/// pnpm's reporter dispatches on.
#[test]
fn skipped_optional_reason_serializes_in_pnpm_form() {
    let cases = [
        (SkippedOptionalReason::BuildFailure, "build_failure"),
        (SkippedOptionalReason::FetchFailure, "fetch_failure"),
        (SkippedOptionalReason::UnsupportedEngine, "unsupported_engine"),
        (SkippedOptionalReason::UnsupportedPlatform, "unsupported_platform"),
        (SkippedOptionalReason::ResolutionFailure, "resolution_failure"),
    ];
    for (reason, expected) in cases {
        let json = serde_json::to_string(&reason).expect("serialize reason");
        assert_eq!(json, format!(r#""{expected}""#), "{reason:?} must serialize as {expected:?}");
    }
}

#[test]
fn peer_dependency_issues_event_matches_pnpm_wire_shape() {
    let event = LogEvent::PeerDependencyIssues(PeerDependencyIssuesLog {
        level: LogLevel::Debug,
        issues_by_projects: serde_json::json!({
            ".": {
                "bad": {
                    "react": [{
                        "parents": [{ "name": "react-inspector", "version": "6.0.2" }],
                        "optional": false,
                        "wantedRange": "^18.0.0",
                        "foundVersion": "19.1.0",
                        "resolvedFrom": [],
                    }],
                },
                "missing": {},
                "conflicts": [],
                "intersections": {},
            },
        }),
    });
    let envelope = Envelope { time: 1_700_000_000_000, hostname: "host", pid: 4242, event: &event };
    let json: Value = envelope
        .pipe_ref(serde_json::to_string)
        .expect("serialize envelope")
        .pipe_as_ref(serde_json::from_str)
        .expect("parse JSON");

    assert_eq!(json["name"], "pnpm:peer-dependency-issues");
    assert_eq!(json["level"], "debug");
    assert_eq!(json["issuesByProjects"]["."]["bad"]["react"][0]["foundVersion"], "19.1.0");
}

/// `pnpm:unused-override` matches pnpm's wire shape: `prefix` and
/// `selector` at the top level alongside the envelope `level`.
#[test]
fn unused_override_event_matches_pnpm_wire_shape() {
    let event = LogEvent::UnusedOverride(UnusedOverrideLog {
        level: LogLevel::Debug,
        prefix: "/projects/x".to_string(),
        selector: "foo>bar".to_string(),
    });
    let envelope = Envelope { time: 1_700_000_000_000, hostname: "host", pid: 4242, event: &event };
    let json: Value = envelope
        .pipe_ref(serde_json::to_string)
        .expect("serialize envelope")
        .pipe_as_ref(serde_json::from_str)
        .expect("parse JSON");
    assert_eq!(json["name"], "pnpm:unused-override");
    assert_eq!(json["level"], "debug");
    assert_eq!(json["prefix"], "/projects/x");
    assert_eq!(json["selector"], "foo>bar");
}

#[test]
fn side_effects_cache_hit_names_the_package() {
    let event = LogEvent::SideEffectsCacheHit(crate::SideEffectsCacheHitLog {
        level: LogLevel::Debug,
        prefix: "/projects/x".to_string(),
        dep_path: "esbuild@0.21.5".to_string(),
        pkg_name: "esbuild".to_string(),
        pkg_version: "0.21.5".to_string(),
    });
    assert_eq!(
        serde_json::to_value(&event).unwrap(),
        serde_json::json!({
            "name": "pnpm:side-effects-cache-hit",
            "level": "debug",
            "prefix": "/projects/x",
            "depPath": "esbuild@0.21.5",
            "pkgName": "esbuild",
            "pkgVersion": "0.21.5",
        }),
    );
}
