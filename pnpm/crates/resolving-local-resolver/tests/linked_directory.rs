use pnpm_resolving_local_resolver::{
    WantedLocalDependency,
    linked_directory,
};
use std::path::Path;

fn linked(bare_specifier: &str, injected: bool) -> Option<std::path::PathBuf> {
    let wanted = WantedLocalDependency { bare_specifier: bare_specifier.to_string(), injected };
    linked_directory(&wanted, Path::new("/workspace/packages/a"))
}

#[test]
fn links_a_link_specifier_and_an_uninjected_directory_path() {
    let expected = Some(Path::new("/workspace/packages/b").to_path_buf());
    for (specifier, injected) in [("link:../b", false), ("link:../b", true), ("../b", false)] {
        assert_eq!(linked(specifier, injected), expected, "{specifier}, injected: {injected}");
    }
}

#[test]
#[cfg_attr(not(unix), ignore = "a colon is a plain file name character only on Unix")]
fn links_a_directory_path_with_an_unclaimed_colon_prefix() {
    let expected = Some(Path::new("/workspace/packages/a/ab:c/d").to_path_buf());
    for specifier in ["ab:c/d", "./ab:c/d"] {
        assert_eq!(linked(specifier, false), expected, "{specifier}");
    }
}

#[test]
fn copies_or_declines_everything_else() {
    for (specifier, injected) in [
        ("../b", true),
        ("file:../b", false),
        ("../b.tgz", false),
        ("workspace:../b", false),
        ("workspace:*", false),
        ("^1.0.0", false),
        ("npm:@scope/b@^1.0.0", false),
        ("github:owner/b", false),
        ("git+https://example.com/owner/b.git", false),
    ] {
        assert_eq!(linked(specifier, injected), None, "{specifier}, injected: {injected}");
    }
}
