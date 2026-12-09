use super::{
    Host,
    PackError,
    api,
    fixture,
    json,
    touch,
};
use crate::dotenv::{
    is_dotenv_file,
    named_in_files,
};
use pnpm_reporter::SilentReporter;
use serde_json::Value;

fn rejected_files(error: PackError) -> Vec<String> {
    let PackError::UnlistedDotenvFiles { files, .. } = error else {
        panic!("expected UnlistedDotenvFiles, got {error:?}");
    };
    files
        .split("\n  ")
        .map(str::to_string)
        .collect()
}

#[test]
fn refuses_to_pack_unlisted_dotenv_files() {
    let (dir, opts) = fixture(&json!({ "name": "foo", "version": "1.0.0" }));
    touch(dir.path(), "index.js", "");
    touch(dir.path(), ".env", "SECRET=1\n");
    touch(dir.path(), "config/.env.local", "SECRET=2\n");
    touch(dir.path(), ".env.example", "SECRET=\n");

    let error = api::<SilentReporter, Host>(&opts).unwrap_err();

    assert_eq!(rejected_files(error), [".env", "config/.env.local"]);
    assert!(
        !dir.path()
            .join("foo-1.0.0.tgz")
            .exists(),
    );
}

#[cfg(unix)]
#[test]
fn control_characters_in_packed_paths_are_stripped_from_the_error() {
    let (dir, opts) = fixture(&json!({ "name": "foo", "version": "1.0.0" }));
    touch(dir.path(), "a\u{1b}[2J\nWARN forged/.env", "SECRET=1\n");

    let error = api::<SilentReporter, Host>(&opts).unwrap_err();

    assert_eq!(rejected_files(error), ["a[2JWARN forged/.env"]);
}

#[test]
fn dotenv_files_named_in_files_are_packed() {
    let (dir, opts) = fixture(&json!({
        "name": "foo",
        "version": "1.0.0",
        "files": ["index.js", ".env"],
    }));
    touch(dir.path(), "index.js", "");
    touch(dir.path(), ".env", "PUBLIC=1\n");

    let result = api::<SilentReporter, Host>(&opts).unwrap();

    assert!(result.contents.contains(&".env".to_string()));
}

#[test]
fn dotenv_files_are_recognized_by_basename() {
    assert!(is_dotenv_file(".env"));
    assert!(is_dotenv_file("nested/dir/.env.production"));
    assert!(!is_dotenv_file(".env.example"));
    assert!(!is_dotenv_file("config/.env.sample"));
    assert!(!is_dotenv_file(".envrc"));
    assert!(!is_dotenv_file("env"));
}

fn is_named_in_files(path: &str, entries: &[&str]) -> bool {
    let entries: Vec<Value> = entries
        .iter()
        .map(|entry| json!(entry))
        .collect();
    named_in_files(&entries)(path)
}

#[test]
fn only_entries_that_name_the_dotenv_file_count_as_listing_it() {
    assert!(is_named_in_files("config/.env", &["./config/.env"]));
    assert!(is_named_in_files("config/.env", &["**/.env"]));
    assert!(is_named_in_files("config/.env.local", &["config/.env*"]));
    assert!(!is_named_in_files("config/.env", &["config"]));
    assert!(!is_named_in_files("config/.env", &["config/**"]));
    assert!(!is_named_in_files("config/.env", &[".env"]));
    assert!(!is_named_in_files("config/.env", &[".env", "config/.env.other"]));
    assert!(!is_named_in_files(".env", &["dist/.env*"]));
    assert!(!is_named_in_files("node_modules/dep/.env", &["dist/.env*"]));
    assert!(is_named_in_files(".env.local", &[".env*", "!.env.production"]));
    assert!(!is_named_in_files(".env.production", &[".env*", "!.env.production"]));
    assert!(is_named_in_files(".env", &[".env", "!.env*"]));
    assert!(is_named_in_files("config/.env", &["./config/.env", "!**/.env"]));
    assert!(!is_named_in_files(
        "node_modules/dep/.env",
        &["node_modules/dep/.env", "!node_modules/dep/.env"],
    ));
    assert!(!is_named_in_files(
        "node_modules/dep/.env",
        &["node_modules/dep/.env", "!node_modules//dep/.env"],
    ));
    assert!(!is_named_in_files(
        "node_modules/dep/.env",
        &["!node_modules/dep/.env", "node_modules/dep/.env"],
    ));
    assert!(!is_named_in_files(
        "node_modules/dep/.env",
        &["node_modules/dep/.env", "!node_modules/DEP/.env"],
    ));
    assert!(is_named_in_files("config/.ENV", &["config/.env", "!**/.env"]));
    assert!(!is_named_in_files(".env", &["**", ".env/"]));
    assert!(is_named_in_files(".env", &[".env", "!.env/"]));
    assert!(is_named_in_files("config/.env", &["config/{.env,.env.local}"]));
    assert!(is_named_in_files("config/.env.local", &["config/@(.env|.env.local)"]));
    assert!(!is_named_in_files("config/.env.production", &["config/{.env,.env.local}"]));
    assert!(!is_named_in_files("config/.env", &["config/!(.env.local)"]));
    assert!(!is_named_in_files("config/.env.production", &["config/!(.env.local)"]));
    assert!(!is_named_in_files("config/.env", &["config/!(@(.env.local|x))"]));
    assert!(!is_named_in_files("config/.env", &["config/{.env.example,.*}"]));
    assert!(!is_named_in_files("config/.env", &["config/@(.env.example|.*)"]));
    assert!(!is_named_in_files("config/.env", &["config/.env.example", "config/.*"]));
    assert!(is_named_in_files("config/.env", &["{config,lib}/.env"]));
    assert!(is_named_in_files("config/.env", &["config/+(.env|.env.local)"]));
    assert!(is_named_in_files("config/.env.local", &["config/?(.env.local|x)"]));
    assert!(is_named_in_files("config/.env", &["config/*(.env)"]));
    assert!(!is_named_in_files("config/private/.env", &["config/!(@(private|secret))/.env"]));
    assert!(is_named_in_files("config/public/.env", &["config/!(@(private|secret))/.env"]));
    assert!(!is_named_in_files("config/.env", &["config/{.env,x}", "!config/{.env,y}"]));
}

#[test]
fn dotenv_files_named_by_brace_alternatives_are_packed() {
    let (dir, opts) = fixture(&json!({
        "name": "foo", "version": "1.0.0", "files": ["config/{.env,.env.local}"],
    }));
    touch(dir.path(), "config/.env", "PUBLIC=1\n");
    touch(dir.path(), "config/.env.local", "PUBLIC=2\n");

    let result = api::<SilentReporter, Host>(&opts).unwrap();

    assert!(result.contents.contains(&"config/.env".to_string()));
    assert!(result.contents.contains(&"config/.env.local".to_string()));
}

#[test]
fn a_negated_extglob_does_not_name_the_dotenv_files_it_matches() {
    let (dir, opts) = fixture(&json!({
        "name": "foo", "version": "1.0.0", "files": ["config/!(.env.local)"],
    }));
    touch(dir.path(), "config/.env", "SECRET=1\n");

    let error = api::<SilentReporter, Host>(&opts).unwrap_err();

    assert_eq!(rejected_files(error), ["config/.env"]);
}

#[test]
fn a_files_negation_excludes_a_dotenv_file_inside_a_listed_directory() {
    let (dir, opts) = fixture(&json!({
        "name": "foo", "version": "1.0.0", "files": ["dist", "!dist/.env"],
    }));
    touch(dir.path(), "dist/index.js", "");
    touch(dir.path(), "dist/.env", "SECRET=1\n");

    let result = api::<SilentReporter, Host>(&opts).unwrap();

    assert!(result.contents.contains(&"dist/index.js".to_string()));
    assert!(!result.contents.contains(&"dist/.env".to_string()));
}

#[test]
fn listing_a_dotenv_directory_does_not_allow_the_files_in_it() {
    let (dir, opts) = fixture(&json!({
        "name": "foo", "version": "1.0.0", "files": ["config/.env"],
    }));
    touch(dir.path(), "config/.env/.env.local", "SECRET=1\n");

    let error = api::<SilentReporter, Host>(&opts).unwrap_err();

    assert_eq!(rejected_files(error), ["config/.env/.env.local"]);
}
