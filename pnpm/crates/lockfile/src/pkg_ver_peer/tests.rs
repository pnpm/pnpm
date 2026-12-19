use super::{
    ParsePkgVerPeerError,
    PkgVerPeer,
    Prefix,
    VersionPart,
};
use node_semver::Version;
use pretty_assertions::assert_eq;

fn assert_ver_peer<Ver, Peer>(received: PkgVerPeer, expected_version: Ver, expected_peer: Peer)
where
    Ver: Into<Version>,
    Peer: Into<String>,
{
    dbg!(&received);
    let expected_version = VersionPart::Semver(expected_version.into());
    let expected_peer = expected_peer.into();
    assert_eq!((received.version(), received.peer()), (&expected_version, expected_peer.as_str()));
    assert_eq!(received.into_tuple(), (expected_version, expected_peer));
}

fn decode_encode_case<Decode, Encode>(input: &str, decode: Decode, encode: Encode)
where
    Decode: Fn(&str) -> PkgVerPeer,
    Encode: Fn(&PkgVerPeer) -> String,
{
    eprintln!("CASE: {input:?}");
    let peer_ver = decode(input);
    dbg!(&peer_ver);
    let output = encode(&peer_ver);
    assert_eq!(input, output);
}

#[test]
fn parse_ok() {
    fn case<Ver, Peer>(input: &'static str, (expected_version, expected_peer): (Ver, Peer))
    where
        Ver: Into<Version>,
        Peer: Into<String>,
    {
        eprintln!("CASE: {input:?}");
        assert_ver_peer(input.parse().unwrap(), expected_version, expected_peer);
    }

    case(
        "1.21.3(@types/react@17.0.49)(react-dom@17.0.2)(react@17.0.2)",
        ((1, 21, 3), "(@types/react@17.0.49)(react-dom@17.0.2)(react@17.0.2)"),
    );
    case("1.21.3(react@17.0.2)", ((1, 21, 3), "(react@17.0.2)"));
    case(
        "1.21.3-rc.0(react@17.0.2)",
        ("1.21.3-rc.0".parse::<Version>().unwrap(), "(react@17.0.2)"),
    );
    case("1.21.3", ((1, 21, 3), ""));
    case("1.21.3-rc.0", ("1.21.3-rc.0".parse::<Version>().unwrap(), ""));
}

#[test]
fn parse_err() {
    macro_rules! case {
        ($input:expr => $message:expr, $variant:pat) => {{
            let input = $input;
            eprintln!("CASE: {input:?}");
            let error = input.parse::<PkgVerPeer>().unwrap_err();
            dbg!(&error);
            assert_eq!(error.to_string(), $message);
            assert!(matches!(error, $variant));
        }};
    }
    case!("1.21.3(@types/react@17.0.49)(react-dom@17.0.2)(react@17.0.2" => "Mismatch parenthesis", ParsePkgVerPeerError::MismatchParenthesis);
    case!("1.21.3(" => "Mismatch parenthesis", ParsePkgVerPeerError::MismatchParenthesis);
    case!("1.21.3)" => "Mismatch parenthesis", ParsePkgVerPeerError::MismatchParenthesis);
    case!("file:" => "Empty path after `file:` scheme", ParsePkgVerPeerError::EmptyFilePath);
    case!("runtime:file:packages/pkg" => "`runtime:` and `file:` schemes are mutually exclusive", ParsePkgVerPeerError::ConflictingSchemes);
}

#[test]
fn deserialize_ok() {
    fn case<Ver, Peer>(input: &'static str, (expected_version, expected_peer): (Ver, Peer))
    where
        Ver: Into<Version>,
        Peer: Into<String>,
    {
        eprintln!("CASE: {input:?}");
        assert_ver_peer(serde_saphyr::from_str(input).unwrap(), expected_version, expected_peer);
    }

    case(
        "1.21.3(@types/react@17.0.49)(react-dom@17.0.2)(react@17.0.2)",
        ((1, 21, 3), "(@types/react@17.0.49)(react-dom@17.0.2)(react@17.0.2)"),
    );
    case("1.21.3(react@17.0.2)", ((1, 21, 3), "(react@17.0.2)"));
    case(
        "1.21.3-rc.0(react@17.0.2)",
        ("1.21.3-rc.0".parse::<Version>().unwrap(), "(react@17.0.2)"),
    );
    case("1.21.3", ((1, 21, 3), ""));
    case("1.21.3-rc.0", ("1.21.3-rc.0".parse::<Version>().unwrap(), ""));
}

#[test]
fn parse_to_string() {
    for input in [
        "1.21.3(@types/react@17.0.49)(react-dom@17.0.2)(react@17.0.2)",
        "1.21.3(react@17.0.2)",
        "1.21.3-rc.0(react@17.0.2)",
        "1.21.3",
        "1.21.3-rc.0",
    ] {
        let parsed: PkgVerPeer = input.parse().unwrap();
        assert_eq!(parsed.to_string(), input);
    }
}

#[test]
fn deserialize_serialize() {
    let case = |input| {
        decode_encode_case(
            input,
            |input| serde_saphyr::from_str(input).unwrap(),
            |ver_peer| {
                crate::serialize_yaml::to_string(&ver_peer)
                    .unwrap()
                    .trim()
                    .to_string()
            },
        );
    };
    case("1.21.3(@types/react@17.0.49)(react-dom@17.0.2)(react@17.0.2)");
    case("1.21.3(react@17.0.2)");
    case("1.21.3-rc.0(react@17.0.2)");
    case("1.21.3");
    case("1.21.3-rc.0");
}

/// Pnpm v11 writes runtime depPaths with a `runtime:` prefix in
/// front of the semver (e.g. `node@runtime:22.0.0` in the
/// lockfile's `packages:` / `snapshots:` keys). Pacquet's parser
/// must accept the prefix and preserve it through Display so a
/// `serde_saphyr` round-trip stays byte-stable.
#[test]
fn parse_runtime_prefix_round_trips() {
    let parsed: PkgVerPeer = "runtime:22.0.0".parse().expect("parse runtime version");
    dbg!(&parsed);
    assert_eq!(parsed.prefix(), Prefix::Runtime);
    assert_eq!(parsed.version_semver(), Some(&"22.0.0".parse::<Version>().unwrap()));
    assert_eq!(parsed.peer(), "");
    assert_eq!(parsed.to_string(), "runtime:22.0.0");
}

/// A registry tool's version part names the tool before its version, since
/// a registry name has slashes a package name cannot have.
#[test]
fn a_registry_tool_names_itself_in_the_version_part() {
    let parsed: PkgVerPeer = "aqua:jqlang/jq@1.8.2".parse().expect("parse tool version");
    assert_eq!(parsed.prefix(), Prefix::Aqua);
    assert!(parsed.prefix().is_tool());
    assert_eq!(parsed.registry_tool(), Some(("jqlang/jq", "1.8.2")));
    assert_eq!(parsed.version_semver(), None);
    assert_eq!(parsed.to_string(), "aqua:jqlang/jq@1.8.2");
    let nested: PkgVerPeer = "aqua:kubernetes/kubernetes/kubectl@1.31.14".parse().unwrap();
    assert_eq!(nested.registry_tool(), Some(("kubernetes/kubernetes/kubectl", "1.31.14")));
    for other in ["runtime:22.0.0", "runtime:rc", "runtime:jqlang/jq@1.8.2", "jqlang/jq@1.8.2"] {
        let parsed: PkgVerPeer = other.parse().expect("parse version");
        assert_eq!(parsed.registry_tool(), None, "{other}");
    }
}

#[test]
fn a_github_release_tool_names_its_repository_in_the_version_part() {
    let parsed: PkgVerPeer =
        "gh-release:mitsuhiko/insta@1.49.0".parse().expect("parse tool version");
    assert_eq!(parsed.prefix(), Prefix::GhRelease);
    assert!(parsed.prefix().is_tool());
    assert_eq!(parsed.registry_tool(), Some(("mitsuhiko/insta", "1.49.0")));
    assert_eq!(parsed.to_string(), "gh-release:mitsuhiko/insta@1.49.0");
}

#[test]
fn a_python_tool_keeps_its_version_as_pep_440_spells_it() {
    for version in ["4.0.1", "1.0rc1", "2024.1.post1", "1!2.0", "1.0+cpu"] {
        let parsed: PkgVerPeer = format!("pypi:{version}").parse().expect("parse tool version");
        assert_eq!(parsed.prefix(), Prefix::Pypi);
        assert!(parsed.prefix().is_project_tool());
        assert_eq!(parsed.pypi_version(), Some(version));
        assert_eq!(parsed.named_tool_version(), Some(version));
        assert_eq!(parsed.crate_version(), None);
        assert_eq!(parsed.version_semver(), None);
        assert_eq!(parsed.to_string(), format!("pypi:{version}"));
    }
    let npm: PkgVerPeer = "4.0.1".parse().expect("parse version");
    assert_eq!(npm.pypi_version(), None);
}

#[test]
fn a_crate_tool_keeps_its_version_as_cargo_spells_it() {
    let parsed: PkgVerPeer = "crate:0.9.100".parse().expect("parse tool version");
    assert_eq!(parsed.prefix(), Prefix::Crate);
    assert!(parsed.prefix().is_tool());
    assert_eq!(parsed.crate_version(), Some("0.9.100"));
    assert_eq!(parsed.version_semver(), None);
    assert!(!parsed.version().is_registry());
    assert_eq!(parsed.to_string(), "crate:0.9.100");
    let with_build: PkgVerPeer = "crate:1.0.0+001".parse().expect("parse tool version");
    assert_eq!(with_build.crate_version(), Some("1.0.0+001"));
    assert_eq!(with_build.to_string(), "crate:1.0.0+001");
    for other in ["0.9.100", "runtime:0.9.100", "aqua:jqlang/jq@1.8.2"] {
        let parsed: PkgVerPeer = other.parse().expect("parse version");
        assert_eq!(parsed.crate_version(), None, "{other}");
    }
}

/// The `runtime:` prefix composes with the peer-dependency suffix.
/// In real lockfiles a runtime entry never carries a peer (pnpm
/// doesn't write one), but pacquet's parser doesn't need to make
/// that assumption, pin the combinatorial behavior here so a
/// future runtime-with-peer fixture parses cleanly rather than
/// erroring.
#[test]
fn parse_runtime_prefix_with_peer_suffix() {
    let parsed: PkgVerPeer =
        "runtime:22.0.0(node@22.0.0)".parse().expect("parse runtime with peer");
    dbg!(&parsed);
    assert_eq!(parsed.prefix(), Prefix::Runtime);
    assert_eq!(parsed.version_semver(), Some(&"22.0.0".parse::<Version>().unwrap()));
    assert_eq!(parsed.peer(), "(node@22.0.0)");
    assert_eq!(parsed.to_string(), "runtime:22.0.0(node@22.0.0)");
}

#[test]
fn parse_bare_semver_has_no_prefix() {
    let parsed: PkgVerPeer = "1.21.3".parse().expect("parse bare");
    assert_eq!(parsed.prefix(), Prefix::None);
    assert_eq!(parsed.to_string(), "1.21.3");
}

/// A version string that *looks* like a prefix mid-name (i.e.
/// `1.21.3-runtime:`) must NOT be parsed as a `runtime:` prefix,
/// the prefix detection is anchored at the start. This pins the
/// `strip_prefix` choice (vs. e.g. `contains`) so a regression
/// can't accidentally widen the match.
#[test]
fn parse_runtime_substring_in_version_is_not_a_prefix() {
    // `1.21.3-runtime` is a valid semver pre-release tag.
    let parsed: PkgVerPeer = "1.21.3-runtime".parse().expect("parse semver pre-release");
    assert_eq!(parsed.prefix(), Prefix::None);
    assert_eq!(parsed.version_semver(), Some(&"1.21.3-runtime".parse::<Version>().unwrap()));
}

/// Serde round-trip on a runtime version, pacquet stores
/// `PkgVerPeer` inside `ResolvedDependencySpec`, `PkgNameVerPeer`,
/// and others; their serde proxies through `PkgVerPeer`'s
/// `try_from = "Cow<str>"` / `into = "String"` impls, so this
/// test pins the wire shape end-to-end.
#[test]
fn serde_round_trip_runtime_prefix() {
    let parsed: PkgVerPeer = serde_saphyr::from_str("runtime:22.0.0").expect("deserialize runtime");
    assert_eq!(parsed.prefix(), Prefix::Runtime);
    assert_eq!(parsed.version_semver(), Some(&"22.0.0".parse::<Version>().unwrap()));
    let serialized = serde_saphyr::to_string(&parsed)
        .expect("serialize")
        .trim()
        .to_string();
    assert_eq!(serialized, "runtime:22.0.0");
}

#[test]
fn parse_file_prefix_round_trips() {
    let parsed: PkgVerPeer = "file:packages/pkg".parse().expect("parse file version");
    dbg!(&parsed);
    assert_eq!(parsed.prefix(), Prefix::None);
    assert_eq!(parsed.version(), &VersionPart::File("packages/pkg".to_string()));
    assert_eq!(parsed.version_semver(), None);
    assert_eq!(parsed.peer(), "");
    assert_eq!(parsed.to_string(), "file:packages/pkg");
}

/// Pruned-lockfile peer-variant snapshot keys take this shape, so the
/// `file:` body must compose with the parenthesised peer suffix.
#[test]
fn parse_file_prefix_with_peer_suffix() {
    let parsed: PkgVerPeer = "file:packages/pkg(peer@1.0.0)".parse().expect("parse file with peer");
    assert_eq!(parsed.prefix(), Prefix::None);
    assert_eq!(parsed.version(), &VersionPart::File("packages/pkg".to_string()));
    assert_eq!(parsed.peer(), "(peer@1.0.0)");
    assert_eq!(parsed.to_string(), "file:packages/pkg(peer@1.0.0)");
}

#[test]
fn serde_round_trip_file_prefix() {
    let parsed: PkgVerPeer =
        serde_saphyr::from_str("file:packages/pkg(peer@1.0.0)").expect("deserialize file");
    assert_eq!(parsed.version(), &VersionPart::File("packages/pkg".to_string()));
    let serialized = serde_saphyr::to_string(&parsed)
        .expect("serialize")
        .trim()
        .to_string();
    assert_eq!(serialized, "file:packages/pkg(peer@1.0.0)");
}

/// Pnpm writes a GitHub codeload tarball URL into the version slot of
/// an importer entry when the dependency was specified by URL (the
/// reproduction shape in pnpm/pnpm#11776). The URL has no parentheses
/// and isn't a valid semver, so it falls through to the non-semver
/// branch and round-trips verbatim.
#[test]
fn parse_codeload_tarball_url_round_trips() {
    let url = "https://codeload.github.com/whiskeysockets/libsignal-node/tar.gz/0848bc83347720c322c5087f3bd0d6cd086ffa4b";
    let parsed: PkgVerPeer = url.parse().expect("parse codeload tarball url");
    assert_eq!(parsed.prefix(), Prefix::None);
    assert_eq!(parsed.version(), &VersionPart::NonSemver(url.to_string()));
    assert_eq!(parsed.version_semver(), None);
    assert_eq!(parsed.peer(), "");
    assert_eq!(parsed.to_string(), url);
}

#[test]
fn parse_non_semver_with_peer_suffix() {
    let parsed: PkgVerPeer =
        "https://example.com/foo.tgz(peer@1.0.0)".parse().expect("parse non-semver with peer");
    assert_eq!(parsed.prefix(), Prefix::None);
    assert_eq!(
        parsed.version(),
        &VersionPart::NonSemver("https://example.com/foo.tgz".to_string()),
    );
    assert_eq!(parsed.peer(), "(peer@1.0.0)");
    assert_eq!(parsed.to_string(), "https://example.com/foo.tgz(peer@1.0.0)");
}

/// Patch-hash + peer leg of dep-path parsing. `PkgVerPeer` folds the
/// patch-hash into the `peer` field; only the raw string is what
/// byte-level consumers (lockfile YAML, snapshot keys) compare against.
#[test]
fn parse_patch_hash_then_peer_suffix_round_trip() {
    let raw = "1.0.0(patch_hash=0000)(@types/babel__core@7.1.14)";
    let parsed: PkgVerPeer = raw.parse().expect("parse patch-hash + peer");
    assert_eq!(parsed.version_semver(), Some(&"1.0.0".parse::<Version>().unwrap()));
    assert_eq!(parsed.peer(), "(patch_hash=0000)(@types/babel__core@7.1.14)");
    assert_eq!(parsed.to_string(), raw);
    assert_eq!(parsed.without_peer().to_string(), "1.0.0");
}

#[test]
fn serde_round_trip_non_semver() {
    let url = "https://codeload.github.com/whiskeysockets/libsignal-node/tar.gz/0848bc83347720c322c5087f3bd0d6cd086ffa4b";
    let parsed: PkgVerPeer = serde_saphyr::from_str(url).expect("deserialize non-semver");
    assert_eq!(parsed.version(), &VersionPart::NonSemver(url.to_string()));
    let serialized = serde_saphyr::to_string(&parsed).expect("serialize");
    let round_trip: PkgVerPeer = serde_saphyr::from_str(&serialized).expect("deserialize back");
    assert_eq!(round_trip, parsed);
}

/// Registry-qualified version slots (`<registryName>:<version>`, lockfile
/// format 12.0) parse into their own variant, expose the alias and bare
/// semver, and round-trip byte-stable.
#[test]
fn parse_registry_qualified_round_trip() {
    let raw = "work:1.0.0(react@18.0.0)";
    let parsed: PkgVerPeer = raw.parse().expect("parse registry-qualified");
    assert_eq!(
        parsed.version(),
        &VersionPart::RegistryQualified {
            registry_name: "work".to_string(),
            version: "1.0.0".parse().unwrap(),
        },
    );
    // Bare-semver reuse paths must treat the version as opaque...
    assert_eq!(parsed.version_semver(), None);
    // ...while registry-aware callers read the pair.
    let (registry_name, version) = parsed.registry_qualified().expect("registry qualified");
    assert_eq!(registry_name, "work");
    assert_eq!(version, &"1.0.0".parse::<Version>().unwrap());
    assert_eq!(parsed.peer(), "(react@18.0.0)");
    assert_eq!(parsed.to_string(), raw);
    assert_eq!(parsed.without_peer().to_string(), "work:1.0.0");
}

/// Reserved prefixes keep their existing meaning: `runtime:` stays a
/// prefix with a semver slot, `file:` stays a file path.
#[test]
fn reserved_prefixes_do_not_parse_as_registry_qualified() {
    let runtime: PkgVerPeer = "runtime:22.0.0".parse().expect("parse runtime");
    assert_eq!(runtime.registry_qualified(), None);
    assert_eq!(runtime.version_semver(), Some(&"22.0.0".parse::<Version>().unwrap()));

    let file: PkgVerPeer = "file:pkg-1.0.0".parse().expect("parse file");
    assert_eq!(file.registry_qualified(), None);
    assert_eq!(file.version(), &VersionPart::File("pkg-1.0.0".to_string()));

    // A non-semver remainder is not registry-qualified.
    let opaque: PkgVerPeer = "work:not-semver".parse().expect("parse opaque");
    assert_eq!(opaque.registry_qualified(), None);
    assert_eq!(opaque.version(), &VersionPart::NonSemver("work:not-semver".to_string()));
}

#[test]
fn file_directory_parentheses_round_trip_with_peer_groups() {
    for path in ["vendor/(kit)/", "vendor/(kit)/component", "vendor/left(/", "vendor/right)/"] {
        let key = format!("file:{path}(patch_hash=abc)(@example/peer@1.0.0)");
        let parsed: PkgVerPeer = key.parse().unwrap();
        assert_eq!(parsed.version(), &VersionPart::File(path.to_string()));
        assert_eq!(parsed.peer(), "(patch_hash=abc)(@example/peer@1.0.0)");
        assert_eq!(parsed.to_string(), key);
    }
}

#[test]
fn tool_prefix_reads_as_runtime() {
    let parsed: PkgVerPeer = "tool:22.0.0(node@22.0.0)".parse().expect("parse tool version");
    assert_eq!(parsed.prefix(), Prefix::Runtime);
    assert_eq!(parsed.version_semver(), Some(&"22.0.0".parse::<Version>().unwrap()));
    assert_eq!(parsed.peer(), "(node@22.0.0)");
    assert_eq!(parsed, "runtime:22.0.0(node@22.0.0)".parse().unwrap());
    assert_eq!(parsed.to_string(), "runtime:22.0.0(node@22.0.0)");
    assert!(matches!(
        "tool:file:packages/pkg".parse::<PkgVerPeer>(),
        Err(ParsePkgVerPeerError::ConflictingSchemes),
    ));
}
