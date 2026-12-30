use std::{
    fs,
    sync::Mutex,
};

use pnpm_config::Config;
use pnpm_lockfile::{
    LockfileResolution,
    RegistryResolution,
};
use pnpm_reporter::{
    LogEvent,
    PromptAction,
    Reporter,
    SilentReporter,
};
use pnpm_resolving_resolver_base::ResolutionPolicyViolation;
use ssri::Integrity;
use tempfile::tempdir;

use super::{
    ApprovalPrompt,
    MinimumReleaseAgeError,
    PolicyExcludes,
    PromptGuard,
    handle_minimum_release_age_violations_with,
};

fn violation(name: &str, version: &str, code: &'static str) -> ResolutionPolicyViolation {
    ResolutionPolicyViolation {
        name: name.parse().expect("valid package name"),
        version: version.to_string(),
        resolution: LockfileResolution::Registry(RegistryResolution {
            integrity: "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="
                .parse::<Integrity>()
                .expect("valid integrity"),
            revision: None,
        }),
        code,
        reason: format!("{name}@{version} is too new"),
    }
}

#[derive(Default)]
struct FakePrompt {
    answer: bool,
    messages: Vec<String>,
}

impl ApprovalPrompt for FakePrompt {
    async fn confirm(
        &mut self,
        message: &str,
        _guard: PromptGuard<impl Reporter>,
    ) -> dialoguer::Result<bool> {
        self.messages.push(message.to_string());
        Ok(self.answer)
    }
}

struct FailingPrompt;

impl ApprovalPrompt for FailingPrompt {
    async fn confirm(
        &mut self,
        _message: &str,
        _guard: PromptGuard<impl Reporter>,
    ) -> dialoguer::Result<bool> {
        Err(std::io::Error::other("prompt input failed").into())
    }
}

// Per-test recording reporter. Its `Mutex<Vec<LogEvent>>` buffer is fn-local,
// so each `#[test]` captures into its own and concurrent tests never share or
// race on it. Each test names the helpers it drives, so every emitted helper is
// used and none needs a `dead_code` allow.
macro_rules! recording_reporter {
    ($($helper:ident),* $(,)?) => {
        static EVENTS: Mutex<Vec<LogEvent>> = Mutex::new(Vec::new());

        struct RecordingReporter;
        impl Reporter for RecordingReporter {
            fn emit(event: &LogEvent) {
                EVENTS.lock().expect("event lock").push(event.clone());
            }
        }

        $( recording_reporter!(@helper $helper); )*
    };

    (@helper reset_events) => {
        fn reset_events() {
            EVENTS.lock().expect("event lock").clear();
        }
    };
    (@helper prompt_actions) => {
        fn prompt_actions() -> Vec<PromptAction> {
            EVENTS
                .lock()
                .expect("event lock")
                .iter()
                .filter_map(|event| match event {
                    LogEvent::Prompt(log) => Some(log.action),
                    _ => None,
                })
                .collect()
        }
    };
    (@helper pnpm_messages) => {
        fn pnpm_messages() -> Vec<String> {
            EVENTS
                .lock()
                .expect("event lock")
                .iter()
                .filter_map(|event| match event {
                    LogEvent::Pnpm(log) => Some(log.message.clone()),
                    _ => None,
                })
                .collect()
        }
    };
    (@helper $unknown:ident) => {
        compile_error!(concat!(
            "unknown `recording_reporter!` helper `",
            stringify!($unknown),
            "`; expected one of: reset_events, prompt_actions, pnpm_messages",
        ));
    };
}

/// Covers <https://github.com/pnpm/pnpm/issues/14835>: `update --no-save`
/// is only refused once a pick actually needs an approval recorded in
/// `pnpm-workspace.yaml`.
#[tokio::test]
async fn strict_no_save_is_rejected_only_once_a_pick_is_immature() {
    let dir = tempdir().expect("temp dir");
    let mut config = Config::new();
    config.minimum_release_age = Some(60);
    config.minimum_release_age_strict = Some(true);
    let mut prompt = FakePrompt { answer: true, messages: Vec::new() };

    handle_minimum_release_age_violations_with::<SilentReporter, _>(
        &config,
        dir.path(),
        &[violation("mature", "1.0.0", "TRUST_DOWNGRADE")],
        true,
        PolicyExcludes::Forbidden,
        &mut prompt,
    )
    .await
    .expect("nothing immature, nothing to approve");

    let error = handle_minimum_release_age_violations_with::<SilentReporter, _>(
        &config,
        dir.path(),
        &[violation("foo", "1.0.0", "MINIMUM_RELEASE_AGE_VIOLATION")],
        true,
        PolicyExcludes::Forbidden,
        &mut prompt,
    )
    .await
    .expect_err("an immature pick cannot be approved without saving");

    assert!(matches!(error, MinimumReleaseAgeError::StrictRequiresSave { .. }));
    assert_eq!(
        error.to_string(),
        "minimumReleaseAgeStrict cannot be combined with --no-save: approval would require writing to minimumReleaseAgeExclude in pnpm-workspace.yaml, which --no-save prevents.\n1 version does not meet the minimumReleaseAge constraint:\n  foo@1.0.0 foo@1.0.0 is too new",
    );
    assert!(prompt.messages.is_empty());
}

/// A dry run writes nothing, so a caller that would have persisted drops to
/// a skip. A refusal is not a write, so it survives.
#[test]
fn a_dry_run_downgrades_a_write_but_not_a_refusal() {
    assert_eq!(PolicyExcludes::Persist.without_writes(), PolicyExcludes::Skip);
    assert_eq!(PolicyExcludes::Skip.without_writes(), PolicyExcludes::Skip);
    assert_eq!(PolicyExcludes::Forbidden.without_writes(), PolicyExcludes::Forbidden);
}

/// Loose mode never needs an approval, so `--no-save` passes through it.
#[tokio::test]
async fn loose_no_save_proceeds_past_an_immature_pick() {
    let dir = tempdir().expect("temp dir");
    let path = dir.path().join("pnpm-workspace.yaml");
    fs::write(&path, "packages:\n  - packages/*\n").expect("write workspace manifest");
    let original = fs::read_to_string(&path).expect("read original");
    let mut config = Config::new();
    config.minimum_release_age = Some(60);
    config.minimum_release_age_strict = Some(false);
    let mut prompt = FakePrompt::default();

    handle_minimum_release_age_violations_with::<SilentReporter, _>(
        &config,
        dir.path(),
        &[violation("foo", "1.0.0", "MINIMUM_RELEASE_AGE_VIOLATION")],
        true,
        PolicyExcludes::Forbidden,
        &mut prompt,
    )
    .await
    .expect("loose mode always proceeds");

    assert!(prompt.messages.is_empty());
    assert_eq!(fs::read_to_string(path).expect("read unchanged manifest"), original);
}

#[tokio::test]
async fn non_interactive_strict_mode_reports_every_immature_pick() {
    let dir = tempdir().expect("temp dir");
    let mut config = Config::new();
    config.minimum_release_age_strict = Some(true);
    let mut prompt = FakePrompt::default();
    let violations = vec![
        violation("zeta", "2.0.0", "MINIMUM_RELEASE_AGE_VIOLATION"),
        violation("zeta", "2.0.0", "MINIMUM_RELEASE_AGE_VIOLATION"),
        violation("alpha", "1.0.0", "MINIMUM_RELEASE_AGE_VIOLATION"),
        violation("ignored", "3.0.0", "TRUST_DOWNGRADE"),
    ];

    let error = handle_minimum_release_age_violations_with::<SilentReporter, _>(
        &config,
        dir.path(),
        &violations,
        false,
        PolicyExcludes::Persist,
        &mut prompt,
    )
    .await
    .expect_err("non-interactive strict mode must fail");

    assert!(matches!(error, MinimumReleaseAgeError::NoMatureMatchingVersion { .. }));
    let message = error.to_string();
    assert!(message.starts_with("2 versions do not meet the minimumReleaseAge constraint:"));
    assert!(message.find("alpha@1.0.0").unwrap() < message.find("zeta@2.0.0").unwrap());
    assert!(!message.contains("ignored"));
    assert!(prompt.messages.is_empty());
}

#[tokio::test]
async fn approval_persists_canonical_excludes_and_brackets_the_prompt() {
    recording_reporter!(reset_events, prompt_actions, pnpm_messages);
    reset_events();
    let dir = tempdir().expect("temp dir");
    fs::write(
        dir.path().join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\nminimumReleaseAgeExclude:\n  - foo@1.0.0\n",
    )
    .expect("write workspace manifest");
    let mut config = Config::new();
    config.minimum_release_age_strict = Some(true);
    config.minimum_release_age_exclude = Some(vec!["foo@1.0.0".to_string()]);
    let mut prompt = FakePrompt { answer: true, messages: Vec::new() };
    let violations = vec![
        violation("foo", "2.0.0", "MINIMUM_RELEASE_AGE_VIOLATION"),
        violation("bar", "3.0.0", "MINIMUM_RELEASE_AGE_VIOLATION"),
        violation("foo", "1.0.0", "MINIMUM_RELEASE_AGE_VIOLATION"),
        violation("foo", "2.0.0", "MINIMUM_RELEASE_AGE_VIOLATION"),
    ];

    handle_minimum_release_age_violations_with::<RecordingReporter, _>(
        &config,
        dir.path(),
        &violations,
        true,
        PolicyExcludes::Persist,
        &mut prompt,
    )
    .await
    .expect("approval should continue");

    assert_eq!(prompt.messages.len(), 1);
    assert_eq!(
        prompt.messages[0],
        "3 versions do not meet the minimumReleaseAge constraint:\n  bar@3.0.0\n  foo@1.0.0\n  foo@2.0.0\nAdd to minimumReleaseAgeExclude in pnpm-workspace.yaml and proceed with the install?",
    );
    let workspace = fs::read_to_string(dir.path().join("pnpm-workspace.yaml"))
        .expect("read workspace manifest");
    assert!(workspace.contains("packages:\n  - packages/*"));
    assert!(workspace.contains("- foo@1.0.0 || 2.0.0"));
    assert!(workspace.contains("- bar@3.0.0"));

    assert_eq!(prompt_actions(), [PromptAction::Start, PromptAction::End]);

    let messages = pnpm_messages();
    assert_eq!(messages.len(), 1);
    assert_eq!(
        messages[0],
        "Added 2 entries to minimumReleaseAgeExclude in pnpm-workspace.yaml (approved at the prompt)",
    );
}

#[tokio::test]
async fn approval_with_single_entry_uses_singular_and_omits_list() {
    recording_reporter!(reset_events, pnpm_messages);
    reset_events();
    let dir = tempdir().expect("temp dir");
    fs::write(dir.path().join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n")
        .expect("write workspace manifest");
    let mut config = Config::new();
    config.minimum_release_age_strict = Some(true);
    let mut prompt = FakePrompt { answer: true, messages: Vec::new() };
    let violations = vec![violation("foo", "1.0.0", "MINIMUM_RELEASE_AGE_VIOLATION")];

    handle_minimum_release_age_violations_with::<RecordingReporter, _>(
        &config,
        dir.path(),
        &violations,
        true,
        PolicyExcludes::Persist,
        &mut prompt,
    )
    .await
    .expect("approval should continue");

    let messages = pnpm_messages();
    assert_eq!(messages.len(), 1);
    assert_eq!(
        messages[0],
        "Added 1 entry to minimumReleaseAgeExclude in pnpm-workspace.yaml (approved at the prompt)",
    );
}

#[tokio::test]
async fn loose_mode_persists_excludes_without_prompting() {
    recording_reporter!(reset_events, pnpm_messages);
    reset_events();
    let dir = tempdir().expect("temp dir");
    fs::write(
        dir.path().join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\nminimumReleaseAgeExclude:\n  - foo@1.0.0\n",
    )
    .expect("write workspace manifest");
    let mut config = Config::new();
    config.minimum_release_age = Some(60);
    config.minimum_release_age_exclude = Some(vec!["foo@1.0.0".to_string()]);
    let mut prompt = FakePrompt::default();
    let violations = vec![
        violation("foo", "2.0.0", "MINIMUM_RELEASE_AGE_VIOLATION"),
        violation("bar", "3.0.0", "MINIMUM_RELEASE_AGE_VIOLATION"),
        violation("ignored", "4.0.0", "TRUST_DOWNGRADE"),
    ];

    handle_minimum_release_age_violations_with::<RecordingReporter, _>(
        &config,
        dir.path(),
        &violations,
        true,
        PolicyExcludes::Persist,
        &mut prompt,
    )
    .await
    .expect("loose mode always proceeds");

    assert!(prompt.messages.is_empty());
    let workspace = fs::read_to_string(dir.path().join("pnpm-workspace.yaml"))
        .expect("read workspace manifest");
    assert!(workspace.contains("- foo@1.0.0 || 2.0.0"));
    assert!(workspace.contains("- bar@3.0.0"));
    let messages = pnpm_messages();
    assert_eq!(messages.len(), 1);
    assert_eq!(
        messages[0],
        "Added 2 entries to minimumReleaseAgeExclude in pnpm-workspace.yaml (set minimumReleaseAgeStrict to true to gate these updates with a prompt):\n  bar@3.0.0\n  foo@2.0.0",
    );
}

#[tokio::test]
async fn global_excludes_are_not_persisted_to_the_workspace_manifest() {
    let dir = tempdir().expect("temp dir");
    fs::write(
        dir.path().join("pnpm-workspace.yaml"),
        "minimumReleaseAgeExclude:\n  - local@1.0.0\n",
    )
    .expect("write workspace manifest");
    let mut config = Config::new();
    config.minimum_release_age = Some(60);
    config.minimum_release_age_exclude =
        Some(vec!["global-only".to_string(), "local@1.0.0".to_string()]);
    let mut prompt = FakePrompt::default();

    handle_minimum_release_age_violations_with::<SilentReporter, _>(
        &config,
        dir.path(),
        &[violation("local", "2.0.0", "MINIMUM_RELEASE_AGE_VIOLATION")],
        true,
        PolicyExcludes::Persist,
        &mut prompt,
    )
    .await
    .expect("loose mode always proceeds");

    assert_eq!(
        fs::read_to_string(dir.path().join("pnpm-workspace.yaml"))
            .expect("read workspace manifest"),
        "minimumReleaseAgeExclude:\n  - local@1.0.0 || 2.0.0\n",
    );
}

#[tokio::test]
async fn excludes_match_double_quote_style_of_workspace_manifest() {
    let dir = tempdir().expect("temp dir");
    fs::write(
        dir.path().join("pnpm-workspace.yaml"),
        "packages:\n  - \"packages/*\"\ntrustPolicy: \"no-downgrade\"\n",
    )
    .expect("write workspace manifest");
    let mut config = Config::new();
    config.minimum_release_age = Some(60);
    let mut prompt = FakePrompt::default();

    handle_minimum_release_age_violations_with::<SilentReporter, _>(
        &config,
        dir.path(),
        &[violation("@better-auth/core", "1.7.3", "MINIMUM_RELEASE_AGE_VIOLATION")],
        true,
        PolicyExcludes::Persist,
        &mut prompt,
    )
    .await
    .expect("loose mode proceeds");

    let content = fs::read_to_string(dir.path().join("pnpm-workspace.yaml"))
        .expect("read workspace manifest");
    assert!(
        content.contains(r#"- "@better-auth/core@1.7.3""#),
        "expected double quoted entry, got:\n{content}",
    );
}

#[tokio::test]
async fn strict_approval_without_persistence_proceeds_but_leaves_the_workspace_manifest_unchanged()
{
    recording_reporter!(reset_events, prompt_actions);
    reset_events();
    let dir = tempdir().expect("temp dir");
    let path = dir.path().join("pnpm-workspace.yaml");
    fs::write(&path, "packages:\n  - packages/*\n").expect("write workspace manifest");
    let original = fs::read_to_string(&path).expect("read original");
    let mut config = Config::new();
    config.minimum_release_age_strict = Some(true);
    let mut prompt = FakePrompt { answer: true, messages: Vec::new() };

    handle_minimum_release_age_violations_with::<RecordingReporter, _>(
        &config,
        dir.path(),
        &[violation("foo", "1.0.0", "MINIMUM_RELEASE_AGE_VIOLATION")],
        true,
        PolicyExcludes::Skip,
        &mut prompt,
    )
    .await
    .expect("approval should continue");

    assert_eq!(prompt.messages.len(), 1);
    assert_eq!(fs::read_to_string(path).expect("read unchanged manifest"), original);
    assert_eq!(prompt_actions(), [PromptAction::Start, PromptAction::End]);
}

#[tokio::test]
async fn loose_mode_without_persistence_leaves_the_workspace_manifest_unchanged() {
    recording_reporter!(reset_events);
    reset_events();
    let dir = tempdir().expect("temp dir");
    let path = dir.path().join("pnpm-workspace.yaml");
    fs::write(&path, "packages:\n  - packages/*\n").expect("write workspace manifest");
    let original = fs::read_to_string(&path).expect("read original");
    let mut config = Config::new();
    config.minimum_release_age = Some(60);
    let mut prompt = FakePrompt::default();

    handle_minimum_release_age_violations_with::<RecordingReporter, _>(
        &config,
        dir.path(),
        &[violation("foo", "1.0.0", "MINIMUM_RELEASE_AGE_VIOLATION")],
        true,
        PolicyExcludes::Skip,
        &mut prompt,
    )
    .await
    .expect("loose mode always proceeds");

    assert!(prompt.messages.is_empty());
    assert_eq!(fs::read_to_string(path).expect("read unchanged manifest"), original);
    assert!(
        EVENTS
            .lock()
            .expect("event lock")
            .is_empty(),
    );
}

#[tokio::test]
async fn denying_approval_leaves_the_workspace_manifest_unchanged() {
    recording_reporter!(reset_events, prompt_actions);
    reset_events();
    let dir = tempdir().expect("temp dir");
    let path = dir.path().join("pnpm-workspace.yaml");
    fs::write(&path, "packages:\n  - packages/*\n").expect("write workspace manifest");
    let original = fs::read_to_string(&path).expect("read original");
    let mut config = Config::new();
    config.minimum_release_age_strict = Some(true);
    let mut prompt = FakePrompt::default();

    let error = handle_minimum_release_age_violations_with::<RecordingReporter, _>(
        &config,
        dir.path(),
        &[violation("foo", "1.0.0", "MINIMUM_RELEASE_AGE_VIOLATION")],
        true,
        PolicyExcludes::Persist,
        &mut prompt,
    )
    .await
    .expect_err("denied approval must abort");

    assert!(matches!(error, MinimumReleaseAgeError::Denied));
    assert_eq!(fs::read_to_string(path).expect("read unchanged manifest"), original);
    assert_eq!(prompt_actions(), [PromptAction::Start, PromptAction::End]);
}

#[tokio::test]
async fn prompt_input_error_releases_the_reporter() {
    recording_reporter!(reset_events, prompt_actions);
    reset_events();
    let dir = tempdir().expect("temp dir");
    let mut config = Config::new();
    config.minimum_release_age_strict = Some(true);

    let error = handle_minimum_release_age_violations_with::<RecordingReporter, _>(
        &config,
        dir.path(),
        &[violation("foo", "1.0.0", "MINIMUM_RELEASE_AGE_VIOLATION")],
        true,
        PolicyExcludes::Persist,
        &mut FailingPrompt,
    )
    .await
    .expect_err("prompt input failure must abort");

    assert!(matches!(error, MinimumReleaseAgeError::Prompt(_)));
    assert_eq!(prompt_actions(), [PromptAction::Start, PromptAction::End]);
}

#[tokio::test]
async fn workspace_dir_receives_excludes_when_lockfile_dir_differs() {
    let workspace_dir = tempdir().expect("workspace temp dir");
    let workspace_path = workspace_dir.path().join("pnpm-workspace.yaml");
    fs::write(&workspace_path, "packages:\n  - packages/*\n").expect("write workspace manifest");

    let lockfile_dir = tempdir().expect("lockfile temp dir");

    let mut config = Config::new();
    config.minimum_release_age = Some(60);
    config.workspace_dir = Some(workspace_dir.path().to_path_buf());
    let mut prompt = FakePrompt::default();

    handle_minimum_release_age_violations_with::<SilentReporter, _>(
        &config,
        lockfile_dir.path(),
        &[violation("foo", "1.0.0", "MINIMUM_RELEASE_AGE_VIOLATION")],
        true,
        PolicyExcludes::Persist,
        &mut prompt,
    )
    .await
    .expect("loose mode proceeds");

    assert!(
        !lockfile_dir
            .path()
            .join("pnpm-workspace.yaml")
            .exists(),
        "should not create a member manifest in the lockfile directory",
    );
    let workspace_manifest =
        fs::read_to_string(&workspace_path).expect("read updated workspace manifest");
    assert!(workspace_manifest.contains("minimumReleaseAgeExclude:"));
    assert!(workspace_manifest.contains("foo@1.0.0"));
}

#[tokio::test]
async fn target_workspace_dir_receives_excludes_when_configured() {
    let target_dir = tempdir().expect("target temp dir");
    let target_path = target_dir.path().join("pnpm-workspace.yaml");
    fs::write(&target_path, "packages:\n  - packages/*\n").expect("write target manifest");

    let install_dir = tempdir().expect("install temp dir");

    let mut config = Config::new();
    config.minimum_release_age_strict = Some(true);
    config.target_workspace_dir = Some(target_dir.path().to_path_buf());
    let mut prompt = FakePrompt { answer: true, ..Default::default() };

    handle_minimum_release_age_violations_with::<SilentReporter, _>(
        &config,
        install_dir.path(),
        &[violation("foo", "1.0.0", "MINIMUM_RELEASE_AGE_VIOLATION")],
        true,
        PolicyExcludes::Persist,
        &mut prompt,
    )
    .await
    .expect("approved exclusions succeed");

    assert!(
        !install_dir
            .path()
            .join("pnpm-workspace.yaml")
            .exists(),
    );
    let target_manifest = fs::read_to_string(&target_path).expect("read updated target manifest");
    assert!(target_manifest.contains("minimumReleaseAgeExclude:"));
    assert!(target_manifest.contains("foo@1.0.0"));
}

#[tokio::test]
async fn concurrent_install_prompts_wait_for_the_previous_answer() {
    recording_reporter!(reset_events, prompt_actions);
    reset_events();
    let first = PromptGuard::<SilentReporter>::acquire().await;
    let waiting = PromptGuard::<RecordingReporter>::acquire();
    let mut second = std::pin::pin!(waiting);
    assert!(futures_util::poll!(&mut second).is_pending());
    assert!(prompt_actions().is_empty());
    drop(first);
    drop(second.await);
    assert_eq!(prompt_actions(), [PromptAction::Start, PromptAction::End]);
}
