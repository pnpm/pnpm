use pnpm_lockfile::Lockfile;
use sha2::{
    Digest,
    Sha256,
};

use super::hash_lockfile;

const LOCKFILE_YAML: &str = "lockfileVersion: '9.0'

importers:

  .:
    dependencies:
      lodash:
        specifier: ^4.17.21
        version: 4.17.21
      react:
        specifier: ^17.0.2
        version: 17.0.2
";

const LOCKFILE_YAML_REORDERED: &str = "lockfileVersion: '9.0'

importers:

  .:
    dependencies:
      react:
        specifier: ^17.0.2
        version: 17.0.2
      lodash:
        specifier: ^4.17.21
        version: 4.17.21
";

const NESTED_LOCKFILE_YAML: &str = "lockfileVersion: '9.0'
ignoredOptionalDependencies:
  - zebra
  - alpha
metadata:
  z: null
  a:
    - z: 'café'
      a: { z: true, a: 42 }
    - [ { z: false, a: -7 }, 3.5, '雪' ]
";

/// Direct dependencies of every shape the `time:` pruning reads: a peer
/// suffix, an npm alias, `file:` and `link:` targets, and every dependency
/// group, next to a transitive entry the pruning drops.
const DEPENDENCY_SHAPES_WITH_TIME_YAML: &str = "lockfileVersion: '9.0'

importers:

  .:
    dependencies:
      react-dom:
        specifier: ^17.0.2
        version: 17.0.2(react@17.0.2)
      lodash-alias:
        specifier: npm:lodash@^4.17.21
        version: lodash@4.17.21
      local-tarball:
        specifier: file:local.tgz
        version: file:local.tgz
      sibling:
        specifier: link:../sibling
        version: link:../sibling
    devDependencies:
      typescript:
        specifier: ^5.0.0
        version: 5.0.4
  packages/app:
    optionalDependencies:
      fsevents:
        specifier: ^2.3.0
        version: 2.3.3

time:
  react-dom@17.0.2: '2021-03-22T14:00:00.000Z'
  lodash@4.17.21: '2021-02-20T15:42:16.891Z'
  local-tarball@file:local.tgz: '2021-01-01T00:00:00.000Z'
  typescript@5.0.4: '2023-04-04T00:00:00.000Z'
  fsevents@2.3.3: '2023-08-22T00:00:00.000Z'
  scheduler@0.20.2: '2020-10-20T00:00:00.000Z'
";

fn parse(yaml: &str) -> Lockfile {
    serde_saphyr::from_str(yaml).expect("parse fixture lockfile")
}

/// Recorded verifications carry this digest, so a change to the hashed
/// bytes orphans every cache entry written before it.
#[test]
fn hash_matches_pinned_digests() {
    for (yaml, expected) in [
        (LOCKFILE_YAML, "c8991e89c9a1098fa78aeb75d8bc7f4c6e5d2781258875e4f9436e03913351ea"),
        (NESTED_LOCKFILE_YAML, "48e073ddc4599b78202df75cd29b986928e7823a2535c6e9d4f001f44e546361"),
    ] {
        assert_eq!(hash_lockfile(&parse(yaml)), expected);
    }
}

/// The digest of the lockfile lowered to a sorted `serde_json::Value` tree,
/// the bytes [`hash_lockfile`] must reproduce without building that tree.
fn hash_via_value_tree(lockfile: &Lockfile) -> String {
    let mut value = serde_json::to_value(lockfile).expect("lower the lockfile");
    pnpm_lockfile::prune_time(&mut value);
    value.sort_all_objects();
    format!("{:x}", Sha256::digest(serde_json::to_vec(&value).expect("serialize the tree")))
}

#[test]
fn hash_matches_the_value_tree_digest() {
    let fixtures = [
        LOCKFILE_YAML.to_string(),
        NESTED_LOCKFILE_YAML.to_string(),
        DEPENDENCY_SHAPES_WITH_TIME_YAML.to_string(),
        with_time("{}"),
        with_time(
            "react@17.0.2: '2021-03-22T14:00:00.000Z'\n  scheduler@0.20.2: '2020-10-20T00:00:00.000Z'",
        ),
    ];
    for yaml in &fixtures {
        let lockfile = parse(yaml);
        assert_eq!(hash_lockfile(&lockfile), hash_via_value_tree(&lockfile), "{yaml}");
    }
}

/// The lockfile's arrays are ordered data (dependency-name lists follow
/// their manifest section), so only object keys are normalized.
#[test]
fn array_order_affects_hash() {
    let original = parse(NESTED_LOCKFILE_YAML);
    let reordered =
        parse(&NESTED_LOCKFILE_YAML.replace("  - zebra\n  - alpha", "  - alpha\n  - zebra"));
    assert_ne!(hash_lockfile(&original), hash_lockfile(&reordered));
}

#[test]
fn hash_is_stable_across_calls() {
    let lockfile = parse(LOCKFILE_YAML);
    let first = hash_lockfile(&lockfile);
    let second = hash_lockfile(&lockfile);
    assert_eq!(first, second);
    assert_eq!(first.len(), 64, "sha256 hex digest is 64 chars");
}

/// `HashMap` key iteration is non-deterministic; sorting every object
/// before hashing is what makes the hash stable.
#[test]
fn key_order_in_yaml_does_not_affect_hash() {
    let original = parse(LOCKFILE_YAML);
    let reordered = parse(LOCKFILE_YAML_REORDERED);
    assert_eq!(hash_lockfile(&original), hash_lockfile(&reordered));
}

/// Without this guarantee the cache could falsely short-circuit on a
/// drifted lockfile.
#[test]
fn semantic_changes_flip_the_hash() {
    let original = parse(LOCKFILE_YAML);
    let drifted = parse(
        "lockfileVersion: '9.0'

importers:

  .:
    dependencies:
      lodash:
        specifier: ^4.17.21
        version: 4.17.21
      react:
        specifier: ^17.0.2
        version: 17.0.2
      vite:
        specifier: ^5.0.0
        version: 5.0.0
",
    );
    assert_ne!(hash_lockfile(&original), hash_lockfile(&drifted));
}

/// The digest has to describe the bytes the lockfile will be saved as,
/// not the in-memory map: a `time:` entry the writer prunes must not
/// move it, or a recorded verification would never be found again.
#[test]
fn a_pruned_time_entry_does_not_move_the_hash() {
    let pruned_to_nothing = parse(&with_time("scheduler@0.20.2: '2020-10-20T00:00:00.000Z'"));
    let empty = parse(&with_time("{}"));
    assert_eq!(hash_lockfile(&pruned_to_nothing), hash_lockfile(&empty));
}

#[test]
fn a_retained_time_entry_flips_the_hash() {
    let direct = parse(&with_time("react@17.0.2: '2021-03-22T14:00:00.000Z'"));
    let empty = parse(&with_time("{}"));
    assert_ne!(hash_lockfile(&direct), hash_lockfile(&empty));
}

/// `entry` is either `depPath: date` lines or the literal `{}`.
fn with_time(entry: &str) -> String {
    let separator = if entry == "{}" { " " } else { "\n  " };
    format!("{LOCKFILE_YAML}\ntime:{separator}{entry}\n")
}
