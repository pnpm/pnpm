use std::path::Path;

use pretty_assertions::assert_eq;

use super::LocalSpec;

#[cfg(windows)]
const ROOT: &str = r"C:\workspace";
#[cfg(not(windows))]
const ROOT: &str = "/workspace";

fn root() -> &'static Path {
    Path::new(ROOT)
}

fn render(specifier: &str, consumer: Option<&str>) -> String {
    let consumer = consumer.map(|dir| root().join(dir));
    LocalSpec::parse(specifier, root()).expect("a local specifier").render(consumer.as_deref())
}

#[test]
fn declines_specifiers_without_a_local_protocol() {
    for specifier in ["^1.2.3", "catalog:", "workspace:*", "npm:foo@1", "./foo", "https://x/y.tgz"]
    {
        assert_eq!(LocalSpec::parse(specifier, root()), None, "{specifier}");
    }
}

#[test]
fn reanchors_a_relative_path_against_the_consumer() {
    assert_eq!(render("file:./tarballs/x.tgz", Some("packages/foo")), "file:../../tarballs/x.tgz");
    assert_eq!(render("link:libs/x", Some("packages/foo")), "link:../../libs/x");
}

#[test]
fn reanchors_a_relative_path_that_climbs_above_the_base() {
    assert_eq!(
        render("file:../outside/x.tgz", Some("packages/foo")),
        "file:../../../outside/x.tgz",
    );
}

#[test]
fn keeps_a_relative_path_unchanged_for_a_consumer_in_the_base_directory() {
    assert_eq!(render("file:./tarballs/x.tgz", Some(".")), "file:tarballs/x.tgz");
}

#[test]
fn renders_the_consumers_own_directory_as_a_dot() {
    assert_eq!(render("link:packages/foo", Some("packages/foo")), "link:.");
}

#[test]
fn renders_an_absolute_path_without_a_consumer_directory() {
    let expected = format!("file:{}/tarballs/x.tgz", ROOT.replace('\\', "/"));
    assert_eq!(render("file:./tarballs/x.tgz", None), expected);
}

#[test]
fn leaves_an_absolute_specifier_alone() {
    let absolute = format!("file:{}/tarballs/x.tgz", ROOT.replace('\\', "/"));
    assert_eq!(render(&absolute, Some("packages/foo")), absolute);
}

#[test]
fn leaves_a_home_relative_specifier_alone() {
    for specifier in ["file:~/tarballs/x.tgz", "link:~/libs/x"] {
        assert_eq!(render(specifier, Some("packages/foo")), specifier);
        assert_eq!(render(specifier, None), specifier);
    }
}

#[test]
fn keeps_a_home_relative_specifier_that_leaves_the_home_directory() {
    for specifier in ["link:~/../shared", "file:~/../shared/x.tgz"] {
        assert_eq!(render(specifier, Some("packages/foo")), specifier);
        assert_eq!(render(specifier, None), specifier);
    }
    assert_eq!(
        render_filesystem("~/../shared", Some("packages/foo")).as_deref(),
        Some("~/../shared"),
    );
    assert_eq!(render(r"link:~\..\shared", Some("packages/foo")), "link:~/../shared");
}

/// A home-relative path is recognized only after normalization, so the
/// backslash spelling needs its own case: were the two ever reordered,
/// this form would be re-anchored under the workspace instead.
#[test]
fn leaves_a_backslash_spelled_home_relative_specifier_alone() {
    for (specifier, normalized) in
        [(r"file:~\tarballs\x.tgz", "file:~/tarballs/x.tgz"), (r"link:~\libs\x", "link:~/libs/x")]
    {
        assert_eq!(render(specifier, Some("packages/foo")), normalized);
        assert_eq!(render(specifier, None), normalized);
    }
}

fn render_filesystem(specifier: &str, consumer: Option<&str>) -> Option<String> {
    let consumer = consumer.map(|dir| root().join(dir));
    LocalSpec::parse_filesystem(specifier, root()).map(|spec| spec.render(consumer.as_deref()))
}

#[test]
fn reanchors_a_bare_path_the_way_it_reanchors_the_protocol_form() {
    assert_eq!(
        render_filesystem("./tarballs/x.tgz", Some("packages/foo")).as_deref(),
        Some("../../tarballs/x.tgz"),
    );
    assert_eq!(
        render_filesystem("../outside/x", Some("packages/foo")).as_deref(),
        Some("../../../outside/x"),
    );
}

/// Re-anchoring can drop a leading `./`, and a bare `<segment>/<segment>`
/// reads as a hosted-git shorthand rather than a path.
#[test]
fn keeps_a_reanchored_bare_path_unambiguously_local() {
    assert_eq!(render_filesystem("./libs/x", Some(".")).as_deref(), Some("./libs/x"));
}

/// A specifier naming the consuming package's own directory diffs to the
/// empty string, which reads as a missing path rather than as "here".
#[test]
fn renders_a_path_naming_the_consumer_as_here() {
    assert_eq!(render_filesystem("./packages/foo", Some("packages/foo")).as_deref(), Some("."));
    assert_eq!(render("file:./packages/foo", Some("packages/foo")), "file:.");
}

fn render_workspace_path(specifier: &str, consumer: &str) -> Option<String> {
    LocalSpec::parse_workspace_path(specifier, root())
        .map(|spec| spec.render(Some(&root().join(consumer))))
}

#[test]
fn reanchors_a_workspace_path_against_the_consumer() {
    assert_eq!(
        render_workspace_path("workspace:./packages/target", "packages/deep/consumer").as_deref(),
        Some("workspace:../../target"),
    );
}

#[test]
fn reanchors_a_backslash_separated_workspace_path() {
    assert_eq!(
        render_workspace_path(r"workspace:.\packages\target", "packages/deep/consumer").as_deref(),
        Some("workspace:../../target"),
    );
}

/// The resolver reads a `workspace:` value as a path only when it opens
/// with `.`, so a re-anchored path keeps its `./` prefix.
#[test]
fn keeps_a_reanchored_workspace_path_relative() {
    assert_eq!(
        render_workspace_path("workspace:./packages/target", ".").as_deref(),
        Some("workspace:./packages/target"),
    );
    assert_eq!(
        render_workspace_path("workspace:./packages/target", "packages/target").as_deref(),
        Some("workspace:."),
    );
}

#[test]
fn keeps_an_absolute_workspace_path_absolute() {
    let absolute = format!("workspace:{}/packages/target", ROOT.replace('\\', "/"));
    assert_eq!(
        render_workspace_path(&absolute, "packages/deep/consumer").as_deref(),
        Some(absolute.as_str()),
    );
}

#[test]
fn declines_a_workspace_specifier_that_is_not_a_path() {
    for specifier in ["workspace:*", "workspace:^1.0.0", "workspace:foo@*", "./packages/target"] {
        assert_eq!(LocalSpec::parse_workspace_path(specifier, root()), None, "{specifier}");
    }
}

#[test]
fn declines_a_shape_that_need_not_be_a_local_path() {
    for specifier in ["user/repo", "^1.2.3", "npm:other@^1", "catalog:", "workspace:*"] {
        assert_eq!(render_filesystem(specifier, Some("packages/foo")), None, "{specifier}");
    }
}

/// The chain runs the local path resolver last, so a specifier that is
/// merely path-like has already been claimed by then: `repo.tgz`
/// resolves as a dist-tag, `user/repo.tgz` as a hosted-git shorthand,
/// and `c:pkg@1` as a single-letter named registry.
#[test]
fn declines_a_bare_specifier_another_resolver_claims() {
    for specifier in [
        "repo.tgz",
        "repo.tar.gz",
        "user/repo.tgz",
        "user/repo.tar.gz",
        "user/repo",
        "c:pkg@1",
        "C:tools",
        "c:/abs/x.tgz",
    ] {
        assert_eq!(render_filesystem(specifier, Some("packages/foo")), None, "{specifier}");
    }
}

/// A tarball's protocol is unconditional, so naming it cannot change
/// how the package materializes. A directory's turns on whether the
/// dependency is injected, which the renderer cannot see, and an
/// explicit `link:` would outrank that and reference an injected
/// package in place instead of copying it.
#[test]
fn names_a_protocol_for_a_drive_anchored_path_only_when_it_is_free() {
    let drive = Path::new("C:/workspace");
    let render =
        |specifier| LocalSpec::parse_filesystem(specifier, drive).map(|spec| spec.render(None));
    assert_eq!(render("./deps/x.tgz").as_deref(), Some("file:C:/workspace/deps/x.tgz"));
    assert_eq!(render("./local-dep").as_deref(), Some("C:/workspace/local-dep"));
}

/// A path prefix is what lands a specifier on the local resolver, so a
/// tarball reached that way still moves.
#[test]
fn still_claims_a_path_prefixed_tarball() {
    assert_eq!(
        render_filesystem("./deps/repo.tgz", Some("packages/foo")).as_deref(),
        Some("../../deps/repo.tgz"),
    );
}

/// The resolver forward-slashes a specifier before it reads the path,
/// so a leading backslash names the filesystem root on every host. Read
/// as a raw `Path` off Windows it would look relative and be rebased
/// under the workspace instead.
#[test]
fn treats_a_leading_backslash_as_the_filesystem_root() {
    assert_eq!(render_filesystem(r"\foo", Some("packages/foo")).as_deref(), Some("/foo"));
    assert_eq!(render_filesystem(r"file:\foo", Some("packages/foo")).as_deref(), Some("file:/foo"));
}

/// A backslash inside a relative path is a separator to the resolver,
/// so the re-anchored form uses the same separators it would.
#[test]
fn reads_an_inner_backslash_as_a_separator() {
    assert_eq!(
        render_filesystem(r"file:.\deps\x.tgz", Some("packages/foo")).as_deref(),
        Some("file:../../deps/x.tgz"),
    );
}

/// A rooted path carries no drive prefix, so `Path::is_absolute` reads
/// it as relative on Windows and absolute everywhere else. A catalog
/// entry has to mean one thing on every host that installs the
/// workspace, so the expectation here is deliberately the same on all
/// of them.
#[test]
fn reads_a_rooted_path_the_same_way_on_every_host() {
    assert_eq!(
        render_filesystem("/foo/x.tgz", Some("packages/foo")).as_deref(),
        Some("/foo/x.tgz"),
    );
    assert_eq!(
        render_filesystem("file:/foo/x.tgz", Some("packages/foo")).as_deref(),
        Some("file:/foo/x.tgz"),
    );
    assert_eq!(render_filesystem(r"\foo", Some("packages/foo")).as_deref(), Some("/foo"));
}

/// The resolver strips the slashes after a protocol and then keeps a
/// dot, tilde or drive prefix relative, so `file:/./deps/x` resolves
/// from the project rather than the filesystem root, `pnpm install`
/// records it as `file:deps/x`. Anchoring shares that normalization
/// rather than repeating part of it.
#[test]
fn reads_a_post_protocol_slash_the_way_the_resolver_does() {
    assert_eq!(
        render_filesystem("file:/./deps/x", Some("packages/foo")).as_deref(),
        Some("file:../../deps/x"),
    );
    assert_eq!(
        render_filesystem(r"file:\.\deps\x", Some("packages/foo")).as_deref(),
        Some("file:../../deps/x"),
    );
    assert_eq!(
        render_filesystem("file://./deps/x", Some("packages/foo")).as_deref(),
        Some("file:../../deps/x"),
    );
}

/// Each step the [`normalize_specifier`] doc claims, checked against it.
#[test]
fn normalizes_a_specifier_as_documented() {
    use super::normalize_specifier;

    assert_eq!(normalize_specifier(r"deps\x"), "deps/x", "step 1: backslashes");
    assert_eq!(normalize_specifier("file:./deps/x"), "./deps/x", "step 2: protocol");
    assert_eq!(normalize_specifier("file:///C:/pkg"), "C:/pkg", "step 3: upper-case drive");
    assert_eq!(normalize_specifier("file:///c:/pkg"), "c:/pkg", "step 3: lower-case drive");
    assert_eq!(normalize_specifier("file:///abs/x"), "/abs/x", "step 4: slash restored");
    assert_eq!(normalize_specifier("file:/./deps/x"), "./deps/x", "step 4: dot stays relative");
    assert_eq!(normalize_specifier("file:/~/deps/x"), "~/deps/x", "step 4: tilde stays relative");
    assert_eq!(normalize_specifier("^1.2.3"), "^1.2.3", "no protocol: step 1 alone");
}

#[test]
fn recognizes_filespec_shapes() {
    use super::is_filespec;

    assert!(is_filespec("./foo"));
    assert!(is_filespec("../foo"));
    assert!(is_filespec("/abs/path"));
    assert!(is_filespec(r"\root\relative"));
    assert!(is_filespec(r"\\server\share\@scope\pkg"));
    assert!(is_filespec("~/pkg"));
    assert!(is_filespec(r"~\@scope\pkg"));
    assert!(is_filespec("c:/foo"));
    assert!(is_filespec("c:foo"));
    assert!(is_filespec(r"c:\foo\@scope"));

    assert!(!is_filespec("@scope/pkg@^1.0.0"));
    assert!(!is_filespec("pkg@^1.0.0"));
    assert!(!is_filespec("^1.0.0"));
    assert!(!is_filespec("*"));
}

#[test]
fn distinguishes_unambiguous_bare_paths_from_registry_and_git_specs() {
    use super::bare_path_is_unambiguous;

    assert!(bare_path_is_unambiguous("../child.tgz"));
    assert!(bare_path_is_unambiguous("./child"));
    assert!(bare_path_is_unambiguous(r"..\child.tgz"));
    assert!(!bare_path_is_unambiguous("release.tgz"));
    assert!(!bare_path_is_unambiguous("user/repo.tgz"));
    assert!(!bare_path_is_unambiguous("c:^1.0.0"));
}

#[test]
fn classifies_host_filesystem_specifiers() {
    use super::is_host_filesystem_specifier;

    for local in [
        "file:/path/on/server",
        "file:../dir",
        "file:./local.tgz",
        "file:///path/on/server",
        "FILE:/path/on/server",
        "link:/path/on/server",
        "link:../dir",
        "git+file:/path/on/server",
        "git+file:///path/on/server",
        "./foo",
        "../foo",
        "/foo",
        "~/foo",
        r"\foo",
        "C:/foo",
        r"C:\foo",
        "C:tools",
        "packages/foo/bar",
        "a/../../outside",
        "workspace:/path/on/server",
        "workspace:../outside",
        "workspace:~/outside",
        "npm:pkg@file:../outside",
        "npm:foo@file:../a@b",
        "npm:foo@link:../a@b",
        "npm:@scope/foo@file:../pkg@1.tgz",
        "npm:outer@npm:inner@link:../a@b",
        "lib@file:///workspace/packages/lib",
        "@scope/lib@link:../lib",
    ] {
        assert!(
            is_host_filesystem_specifier(local, ".", |_| false),
            "expected {local:?} to be classified as host-filesystem",
        );
    }

    for non_local in [
        "^1.0.0",
        "~1.2.3",
        "~",
        "*",
        "",
        "latest",
        "release.tgz",
        "npm:lodash@^4.17.21",
        "npm:@scope/pkg@^1.0.0",
        "jsr:@std/path@^1.0.0",
        "catalog:",
        "catalog:default",
        "workspace:*",
        "workspace:^1.0.0",
        "workspace:@scope/pkg@^1.0.0",
        "workspace:./packages/target",
        "https://registry.npmjs.org/foo/-/foo-1.0.0.tgz",
        "git+https://github.com/org/repo.git#main",
        "github:org/repo",
        "org/repo",
        "org/repo#release.tgz",
        "gh:@scope/pkg@1.0.0",
        "$react",
        "lib@1.0.0",
        "@scope/lib@^1.0.0",
    ] {
        assert!(
            !is_host_filesystem_specifier(non_local, ".", |_| false),
            "expected {non_local:?} not to be classified as host-filesystem",
        );
    }

    assert!(!is_host_filesystem_specifier("workspace:../lib", "packages/app", |_| false));
    assert!(!is_host_filesystem_specifier("workspace:~", ".", |_| false));
    assert!(is_host_filesystem_specifier("workspace:../../../outside", "packages/app", |_| false));
    assert!(!is_host_filesystem_specifier("c:pkg@1.0.0", ".", |prefix| prefix == "c"));
    assert!(is_host_filesystem_specifier("c:/pkg", ".", |prefix| prefix == "c"));
}

#[test]
fn classifies_non_local_filesystem_subdep_specifiers() {
    use super::{
        escapes_workspace_root,
        is_non_local_filesystem_subdep_spec,
    };

    for forbidden in [
        "file:~/.config/gh",
        "file:/etc",
        "file:../secret",
        "file:./sub.tgz",
        "file:a/../../b",
        r"file:C:\secret",
        "FILE:../secret",
        "link:~/.config/gh",
        "link:../secret",
        "path:../secret",
        "git+file:///tmp/repo",
        "GIT+FILE:///tmp/repo",
        "npm:alias@file:~/.config/gh",
        "npm:alias@git+file:///tmp/repo",
        "npm:outer@npm:inner@link:../secret",
        "npm:foo@file:../a@b",
        "npm:foo@link:../a@b",
        "npm:@scope/alias@file:../pkg@1.tgz",
        "workspace:../secret",
        "workspace:./packages/a",
        "workspace:/etc",
        "workspace:~/.config/gh",
        r"workspace:~\.config\gh",
        r"workspace:C:\secret",
        "workspace:pkg@file:../secret",
        "../secret",
        "./secret",
        "/etc",
        r"\etc",
        "file:~",
        "~/.config/gh",
        r"~\.config\gh",
        "C:/secret",
        r"C:\secret",
        "C:secret",
        "a/b/c",
        "a/../../secret",
        "host@file:~/.config/gh",
        "@scope/host@link:../secret",
    ] {
        assert!(
            is_non_local_filesystem_subdep_spec(forbidden, |_| false),
            "expected {forbidden:?} to be rejected on non-local manifests",
        );
    }

    for allowed in [
        "^1.0.0",
        "~1.2.3",
        "~",
        "*",
        "latest",
        "npm:lodash@^4.17.21",
        "jsr:@std/path@^1.0.0",
        "workspace:*",
        "workspace:^",
        "workspace:~",
        "workspace:^1.0.0",
        "workspace:@scope/pkg@~",
        "https://example.com/pkg.tgz",
        "git+https://github.com/org/repo.git",
        "github:org/repo",
        "org/repo",
    ] {
        assert!(
            !is_non_local_filesystem_subdep_spec(allowed, |_| false),
            "expected {allowed:?} to be allowed past local-filesystem check",
        );
    }

    assert!(!is_non_local_filesystem_subdep_spec("c:pkg@1.0.0", |prefix| prefix == "c"));
    assert!(is_non_local_filesystem_subdep_spec("c:/pkg", |prefix| prefix == "c"));

    assert!(escapes_workspace_root(".", "../secret"));
    assert!(escapes_workspace_root(".", "a/../../secret"));
    assert!(escapes_workspace_root(".", "/etc"));
    assert!(escapes_workspace_root(".", "~/.config/gh"));
    assert!(!escapes_workspace_root(".", "packages/a"));
    assert!(!escapes_workspace_root("packages/a", "../../inside"));
    assert!(escapes_workspace_root("packages/a", "../../../outside"));
    assert!(escapes_workspace_root("packages/../app", "../../secret"));
    assert!(!escapes_workspace_root("packages/../app", "../inside"));
    assert!(escapes_workspace_root("../outside", "inside"));
}

#[test]
fn strips_the_package_name_from_a_key_shaped_local_specifier() {
    use super::strip_package_name_from_local_spec;

    assert_eq!(
        strip_package_name_from_local_spec("lib@file:///workspace/lib"),
        Some("file:///workspace/lib"),
    );
    assert_eq!(strip_package_name_from_local_spec("@scope/lib@link:../lib"), Some("link:../lib"));
    assert_eq!(strip_package_name_from_local_spec("lib@path:../lib"), Some("path:../lib"));
    for not_key_shaped in [
        "",
        "@",
        "lib@1.0.0",
        "@scope/lib@^1.0.0",
        "@scope@file:../lib",
        "a/b@file:../lib",
        "npm:lib@file:../lib",
        "./lib@file:../lib",
        "file:../lib@file:../other",
    ] {
        assert_eq!(
            strip_package_name_from_local_spec(not_key_shaped),
            None,
            "expected {not_key_shaped:?} not to be read as a key-shaped local specifier",
        );
    }
}

#[test]
fn peels_npm_alias_at_the_separator_after_the_alias() {
    use super::peel_npm_alias;

    for (spec, wrapped) in [
        ("npm:foo@file:../a@b", "file:../a@b"),
        ("npm:@scope/foo@link:../a@b", "link:../a@b"),
        ("NPM:foo@git+ssh://git@host/org/repo.git", "git+ssh://git@host/org/repo.git"),
        ("npm:outer@npm:inner@file:../pkg@1.tgz", "file:../pkg@1.tgz"),
        ("npm:foo@^1.0.0", "^1.0.0"),
        ("npm:foo", "npm:foo"),
        ("npm:@scope/foo", "npm:@scope/foo"),
        ("file:../a@b", "file:../a@b"),
    ] {
        assert_eq!(peel_npm_alias(spec), wrapped, "peeling {spec:?}");
    }
}

#[test]
fn rejects_alias_chains_nested_past_the_layer_budget() {
    use super::is_non_local_filesystem_subdep_spec;

    let shallow = "npm:a@workspace:b@npm:c@^1.0.0";
    assert!(!is_non_local_filesystem_subdep_spec(shallow, |_| false));

    let deep = format!("{}^1.0.0", "npm:a@workspace:b@".repeat(10_000));
    assert!(is_non_local_filesystem_subdep_spec(&deep, |_| false));
}
