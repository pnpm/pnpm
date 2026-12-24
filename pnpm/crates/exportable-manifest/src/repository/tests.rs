use super::normalize_repository;
use serde_json::{
    Value,
    json,
};

fn normalized(repository: Value) -> Value {
    let mut manifest = json!({});
    manifest["repository"] = repository;
    normalize_repository(manifest.as_object_mut().unwrap());
    manifest["repository"].take()
}

#[test]
fn converts_repository_string_to_object() {
    for (repository, url) in [
        ("github:pnpm/example", "git+https://github.com/pnpm/example.git"),
        ("pnpm/example", "git+https://github.com/pnpm/example.git"),
        ("https://github.com/pnpm/example", "git+https://github.com/pnpm/example.git"),
        ("https://github.com/pnpm/example.git", "git+https://github.com/pnpm/example.git"),
        ("https://www.github.com/pnpm/example", "git+https://github.com/pnpm/example.git"),
        ("git+https://github.com/pnpm/example.git", "git+https://github.com/pnpm/example.git"),
        ("git@github.com:pnpm/example.git", "git+ssh://git@github.com/pnpm/example.git"),
        ("ssh://git@github.com/pnpm/example.git", "git+ssh://git@github.com/pnpm/example.git"),
        ("git+ssh://git@github.com/pnpm/example.git", "git+ssh://git@github.com/pnpm/example.git"),
        ("http://github.com/pnpm/example", "git+ssh://git@github.com/pnpm/example.git"),
        ("git://github.com/pnpm/example.git", "git://github.com/pnpm/example.git"),
        ("gitlab:foo/bar", "git+https://gitlab.com/foo/bar.git"),
        ("https://gitlab.com/group/sub/proj", "git+https://gitlab.com/group/sub/proj.git"),
        ("git://gitlab.com/foo/bar.git", "git://gitlab.com/foo/bar.git"),
        ("bitbucket:foo/bar", "git+https://bitbucket.org/foo/bar.git"),
        ("github:pnpm/example#v1", "git+https://github.com/pnpm/example.git#v1"),
        ("github:pnpm/example#semver:^1", "git+https://github.com/pnpm/example.git#semver:^1"),
        (
            "https://github.com/pnpm/example/tree/main/packages/x",
            "git+https://github.com/pnpm/example.git#main",
        ),
        ("https://example.com/repo.git", "https://example.com/repo.git"),
    ] {
        let output = normalized(json!(repository));
        assert_eq!(output, json!({ "type": "git", "url": url }), "repository: {repository}");
        let keys: Vec<&String> = output
            .as_object()
            .unwrap()
            .keys()
            .collect();
        assert_eq!(keys, ["type", "url"], "repository: {repository}");
    }
}

#[test]
fn normalizes_gist_repository_url() {
    assert_eq!(
        normalized(json!("gist:abc123")),
        json!({ "type": "git", "url": "git+https://gist.github.com/abc123.git" }),
    );
}

#[test]
fn keeps_ownerless_repository_shortcut() {
    assert_eq!(
        normalized(json!("github:skills")),
        json!({ "type": "git", "url": "github:skills" }),
    );
}

#[test]
fn normalizes_repository_object_url() {
    assert_eq!(
        normalized(json!({
            "type": "git",
            "url": "github:pnpm/example",
            "directory": "packages/x",
        })),
        json!({
            "type": "git",
            "url": "git+https://github.com/pnpm/example.git",
            "directory": "packages/x",
        }),
    );
}

#[test]
fn does_not_add_repository_type() {
    assert_eq!(
        normalized(json!({ "url": "https://github.com/pnpm/example" })),
        json!({ "url": "git+https://github.com/pnpm/example.git" }),
    );
}

#[test]
fn keeps_unfixable_repository() {
    for repository in [
        json!(""),
        json!({ "type": "git", "url": 42 }),
        json!(["github:pnpm/example"]),
        json!(true),
    ] {
        assert_eq!(normalized(repository.clone()), repository);
    }
}
