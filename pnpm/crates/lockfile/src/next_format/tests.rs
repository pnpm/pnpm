use crate::Lockfile;
use pretty_assertions::assert_eq;
use std::{
    fmt::Write as _,
    path::Path,
};

fn parse(yaml: &str) -> Lockfile {
    Lockfile::parse(yaml, Path::new("pnpm-lock.yaml"))
        .expect("parse the lockfile")
        .expect("the lockfile has content")
}

const OPTIONAL_PEER_LOCKFILE: &str = text_block_macros::text_block! {
    "lockfileVersion: '9.0'"
    ""
    "importers:"
    ""
    "  .:"
    "    dependencies:"
    "      buffer-impl:"
    "        specifier: ^3.7.0"
    "        version: 3.7.1"
    "      container:"
    "        specifier: ^3.2.0"
    "        version: 3.2.2(buffer-impl@3.7.1)"
    ""
    "packages:"
    ""
    "  buffer-impl@3.7.1:"
    "    resolution: {integrity: sha512-AAAA}"
    ""
    "  container@3.2.2:"
    "    resolution: {integrity: sha512-BBBB}"
    ""
    "  fs-impl@4.8.4:"
    "    resolution: {integrity: sha512-CCCC}"
    "    peerDependencies:"
    "      abort-impl: '*'"
    "      buffer-impl: '*'"
    "    peerDependenciesMeta:"
    "      buffer-impl:"
    "        optional: true"
    ""
    "  path-impl@3.1.2:"
    "    resolution: {integrity: sha512-DDDD}"
    ""
    "snapshots:"
    ""
    "  buffer-impl@3.7.1: {}"
    ""
    "  container@3.2.2(buffer-impl@3.7.1):"
    "    dependencies:"
    "      fs-impl: 4.8.4(buffer-impl@3.7.1)"
    "    transitivePeerDependencies:"
    "      - abort-impl"
    "      - buffer-impl"
    ""
    "  fs-impl@4.8.4(buffer-impl@3.7.1):"
    "    dependencies:"
    "      path-impl: 3.1.2"
    "    optionalDependencies:"
    "      buffer-impl: 3.7.1"
    ""
    "  path-impl@3.1.2: {}"
};

#[test]
fn optional_peer_bound_from_the_root_round_trips() {
    let (yaml, _) = written_and_read(&parse(OPTIONAL_PEER_LOCKFILE));
    let packages = &yaml[yaml.find("\n\t\"packages\"").expect("a packages section")..];
    assert_eq!(
        packages,
        text_block_macros::text_block_fnl! {
            ""
            r#"	"packages": {"#
            r#"		"buffer-impl@3.7.1": {"#
            r#"			"integrity": "sha512-AAAA","#
            "		},"
            ""
            r#"		"container@3.2.2": {"#
            r#"			"integrity": "sha512-BBBB","#
            r#"			"peerDependencies": {"#
            r#"				"buffer-impl": {"#
            r#"					"version": "3.7.1","#
            r#"					"below": true,"#
            "				},"
            "			},"
            r#"			"dependencies": {"#
            r#"				"fs-impl": "4.8.4","#
            "			},"
            "		},"
            ""
            r#"		"fs-impl@4.8.4": {"#
            r#"			"integrity": "sha512-CCCC","#
            r#"			"peerDependencies": {"#
            r#"				"abort-impl": "*","#
            r#"				"buffer-impl": {"#
            r#"					"specifier": "*","#
            r#"					"version": "3.7.1","#
            r#"					"optional": true,"#
            "				},"
            "			},"
            r#"			"dependencies": {"#
            r#"				"path-impl": "3.1.2","#
            "			},"
            "		},"
            ""
            r#"		"path-impl@3.1.2": {"#
            r#"			"integrity": "sha512-DDDD","#
            "		},"
            "	},"
            "}"
        },
    );
}

/// Writes `lockfile` in the next format and reads it back.
fn written_and_read(lockfile: &Lockfile) -> (String, Lockfile) {
    let lockfile = as_next(lockfile.clone());
    let yaml = lockfile.to_yaml_string().expect("render the next format");
    let read = Lockfile::parse(&yaml, Path::new("pnpm-lock.yaml"))
        .expect("parse the next format")
        .expect("the lockfile has content");
    assert_eq!(read, lockfile);
    (yaml, read)
}

#[test]
fn package_that_is_the_peer_of_its_own_dependency_round_trips() {
    let lockfile = parse(text_block_macros::text_block! {
        "lockfileVersion: '9.0'"
        ""
        "importers:"
        ""
        "  .:"
        "    dependencies:"
        "      core:"
        "        specifier: 1.0.0"
        "        version: 1.0.0"
        "      core-next:"
        "        specifier: npm:core@2.0.0"
        "        version: core@2.0.0"
        ""
        "packages:"
        ""
        "  core@1.0.0:"
        "    resolution: {integrity: sha512-AAAA}"
        ""
        "  core@2.0.0:"
        "    resolution: {integrity: sha512-BBBB}"
        ""
        "  helper@1.0.0:"
        "    resolution: {integrity: sha512-CCCC}"
        "    peerDependencies:"
        "      core: '*'"
        ""
        "snapshots:"
        ""
        "  core@1.0.0:"
        "    dependencies:"
        "      helper: 1.0.0(core@1.0.0)"
        ""
        "  core@2.0.0:"
        "    dependencies:"
        "      helper: 1.0.0(core@2.0.0)"
        ""
        "  helper@1.0.0(core@1.0.0):"
        "    dependencies:"
        "      core: 1.0.0"
        ""
        "  helper@1.0.0(core@2.0.0):"
        "    dependencies:"
        "      core: 2.0.0"
    });
    let (yaml, _) = written_and_read(&lockfile);
    assert!(yaml.contains("\t\t\t\t\"helper\": \"1.0.0\",\n"), "{yaml}");
}

/// `parent` binds no peers, so its scope does not say which snapshot of
/// `child` it links. The writer names that snapshot by the binding that
/// tells `child`'s snapshots apart.
#[test]
fn reference_the_scope_does_not_select_names_its_snapshot() {
    let lockfile = parse(text_block_macros::text_block! {
        "lockfileVersion: '9.0'"
        ""
        "importers:"
        ""
        "  .:"
        "    dependencies:"
        "      child:"
        "        specifier: 1.0.0"
        "        version: 1.0.0(react@17.0.0)"
        "      parent:"
        "        specifier: 1.0.0"
        "        version: 1.0.0"
        "      react:"
        "        specifier: 17.0.0"
        "        version: 17.0.0"
        ""
        "packages:"
        ""
        "  child@1.0.0:"
        "    resolution: {integrity: sha512-AAAA}"
        "    peerDependencies:"
        "      react: '*'"
        ""
        "  parent@1.0.0:"
        "    resolution: {integrity: sha512-BBBB}"
        ""
        "  react@17.0.0:"
        "    resolution: {integrity: sha512-CCCC}"
        ""
        "  react@18.0.0:"
        "    resolution: {integrity: sha512-DDDD}"
        ""
        "snapshots:"
        ""
        "  child@1.0.0(react@17.0.0):"
        "    dependencies:"
        "      react: 17.0.0"
        ""
        "  child@1.0.0(react@18.0.0):"
        "    dependencies:"
        "      react: 18.0.0"
        ""
        "  parent@1.0.0:"
        "    dependencies:"
        "      child: 1.0.0(react@18.0.0)"
        ""
        "  react@17.0.0: {}"
        ""
        "  react@18.0.0: {}"
    });
    let (yaml, _) = written_and_read(&lockfile);
    assert!(
        yaml.contains(concat!(
            "\t\t\t\t\"child\": {\n",
            "\t\t\t\t\t\"version\": \"1.0.0\",\n",
            "\t\t\t\t\t\"with\": {\n",
            "\t\t\t\t\t\t\"react\": \"18.0.0\",\n",
            "					},\n",
            "				},\n",
        )),
        "{yaml}",
    );
    assert!(yaml.contains("\t\t\t\t\"child\": \"1.0.0\",\n"), "{yaml}");
    assert!(yaml.contains("\t\t\t\t\"parent\": \"1.0.0\",\n"), "{yaml}");
    assert!(!yaml.contains('('), "{yaml}");
}

/// A project's dependency that names its snapshot leaves out a version
/// that follows from the specifier, as a dependency without `with` does.
#[test]
fn importer_dependency_that_names_its_snapshot_omits_an_implied_version() {
    let lockfile = parse(text_block_macros::text_block! {
        "lockfileVersion: '9.0'"
        ""
        "importers:"
        ""
        "  .:"
        "    dependencies:"
        "      child:"
        "        specifier: 1.0.0"
        "        version: 1.0.0(react@18.0.0)"
        ""
        "  packages/a:"
        "    dependencies:"
        "      child:"
        "        specifier: ^1.0.0"
        "        version: 1.0.0(react@18.0.0)"
        ""
        "  packages/b:"
        "    dependencies:"
        "      parent:"
        "        specifier: 1.0.0"
        "        version: 1.0.0"
        ""
        "packages:"
        ""
        "  child@1.0.0:"
        "    resolution: {integrity: sha512-AAAA}"
        "    peerDependencies:"
        "      react: '*'"
        ""
        "  parent@1.0.0:"
        "    resolution: {integrity: sha512-BBBB}"
        ""
        "  react@17.0.0:"
        "    resolution: {integrity: sha512-CCCC}"
        ""
        "  react@18.0.0:"
        "    resolution: {integrity: sha512-DDDD}"
        ""
        "snapshots:"
        ""
        "  child@1.0.0(react@17.0.0):"
        "    dependencies:"
        "      react: 17.0.0"
        ""
        "  child@1.0.0(react@18.0.0):"
        "    dependencies:"
        "      react: 18.0.0"
        ""
        "  parent@1.0.0:"
        "    dependencies:"
        "      child: 1.0.0(react@17.0.0)"
        ""
        "  react@17.0.0: {}"
        ""
        "  react@18.0.0: {}"
    });
    let (yaml, _) = written_and_read(&lockfile);
    let start = yaml.find("\n\t\"projects\"").expect("an importers section");
    let end = yaml.find("\n\t\"packages\"").expect("a packages section");
    assert_eq!(
        &yaml[start..end],
        text_block_macros::text_block_fnl! {
            ""
            r#"	"projects": {"#
            r#"		".": {"#
            r#"			"dependencies": {"#
            r#"				"child": {"#
            r#"					"specifier": "1.0.0","#
            r#"					"with": {"#
            r#"						"react": "18.0.0","#
            "					},"
            "				},"
            "			},"
            "		},"
            ""
            r#"		"packages/a": {"#
            r#"			"dependencies": {"#
            r#"				"child": {"#
            r#"					"specifier": "^1.0.0","#
            r#"					"version": "1.0.0","#
            r#"					"with": {"#
            r#"						"react": "18.0.0","#
            "					},"
            "				},"
            "			},"
            "		},"
            ""
            r#"		"packages/b": {"#
            r#"			"dependencies": {"#
            r#"				"parent": "1.0.0","#
            "			},"
            "		},"
            "	},"
        },
    );
}

/// An empty `with` on a project's dependency names the copy that binds no
/// peers, where the project's scope would pick the copy that binds one, and
/// it survives a round trip.
#[test]
fn importer_dependency_on_the_unbound_copy_keeps_an_empty_with() {
    let lockfile = parse(text_block_macros::text_block! {
        "lockfileVersion: '9.0'"
        ""
        "importers:"
        ""
        "  .:"
        "    dependencies:"
        "      child:"
        "        specifier: 1.0.0"
        "        version: 1.0.0"
        "      react:"
        "        specifier: 18.0.0"
        "        version: 18.0.0"
        ""
        "  packages/a:"
        "    dependencies:"
        "      child:"
        "        specifier: 1.0.0"
        "        version: 1.0.0(react@18.0.0)"
        "      react:"
        "        specifier: 18.0.0"
        "        version: 18.0.0"
        ""
        "packages:"
        ""
        "  child@1.0.0:"
        "    resolution: {integrity: sha512-AAAA}"
        "    peerDependencies:"
        "      react: '*'"
        "    peerDependenciesMeta:"
        "      react:"
        "        optional: true"
        ""
        "  react@18.0.0:"
        "    resolution: {integrity: sha512-DDDD}"
        ""
        "snapshots:"
        ""
        "  child@1.0.0: {}"
        ""
        "  child@1.0.0(react@18.0.0):"
        "    optionalDependencies:"
        "      react: 18.0.0"
        ""
        "  react@18.0.0: {}"
    });
    let (yaml, _) = written_and_read(&lockfile);
    assert!(yaml.contains(r#""with": {}"#), "the unbound copy is named:\n{yaml}");
}

/// A patched package's key and references carry no patch hash: the hash is
/// in `patchedDependencies`, which the reader applies to the package.
#[test]
fn patched_packages_carry_no_hash() {
    let lockfile = parse(text_block_macros::text_block! {
        "lockfileVersion: '9.0'"
        ""
        "patchedDependencies:"
        "  foo@2.1.0: abc123"
        ""
        "importers:"
        ""
        "  .:"
        "    dependencies:"
        "      foo:"
        "        specifier: ^2.0.0"
        "        version: 2.1.0(patch_hash=abc123)"
        ""
        "packages:"
        ""
        "  foo@2.1.0:"
        "    resolution: {integrity: sha512-AAAA}"
        ""
        "snapshots:"
        ""
        "  foo@2.1.0(patch_hash=abc123): {}"
    });
    let (yaml, _) = written_and_read(&lockfile);
    assert!(
        yaml.contains(concat!(
            "\t\t\t\t\"foo\": {\n",
            "\t\t\t\t\t\"specifier\": \"^2.0.0\",\n",
            "\t\t\t\t\t\"version\": \"2.1.0\",\n",
            "\t\t\t\t},\n",
        )),
        "{yaml}",
    );
    assert!(
        yaml.contains("\n\t\t\"foo@2.1.0\": {\n\t\t\t\"integrity\": \"sha512-AAAA\",\n\t\t},\n"),
        "{yaml}",
    );
    assert!(!yaml.contains("patch_hash"), "{yaml}");
}

/// An importer's dependency is its specifier alone when the version follows
/// from it: an exact version, a `catalog:` entry, with the alias the catalog
/// names, an injected workspace package, through its `packages` entry, under
/// an alias too. A range writes both, and so does a workspace link to a
/// project the lockfile does not list, an exact version that a workspace
/// link stands in for, and a `file:` path that reads differently from the
/// project and from the lockfile's directory. A catalog entry follows the
/// same rule, with the bare version of an `npm:` alias.
#[test]
fn importer_versions_that_follow_from_the_specifier_are_not_written() {
    let lockfile = parse(text_block_macros::text_block! {
        "lockfileVersion: '9.0'"
        ""
        "catalogs:"
        "  default:"
        "    '@scope/renamed':"
        "      specifier: npm:@scope/real@1.0.0"
        "      version: 1.0.0"
        "    pinned:"
        "      specifier: 3.0.0"
        "      version: 3.0.0"
        "    tool:"
        "      specifier: ^2.0.0"
        "      version: 2.1.0"
        ""
        "importers:"
        ""
        "  .:"
        "    dependencies:"
        "      '@scope/renamed':"
        "        specifier: 'catalog:'"
        "        version: '@scope/real@1.0.0'"
        "      exact:"
        "        specifier: 1.2.3"
        "        version: 1.2.3"
        "      injected:"
        "        specifier: workspace:*"
        "        version: file:packages/injected"
        "      injected-alias:"
        "        specifier: workspace:injected@*"
        "        version: injected@file:packages/injected"
        "      pinned:"
        "        specifier: 'catalog:'"
        "        version: 3.0.0"
        "      ranged:"
        "        specifier: ^1.0.0"
        "        version: 1.2.3"
        "      shared:"
        "        specifier: workspace:*"
        "        version: link:../shared"
        "      tool:"
        "        specifier: 'catalog:'"
        "        version: 2.1.0"
        ""
        "  packages/app:"
        "    dependencies:"
        "      lib:"
        "        specifier: file:../lib"
        "        version: file:packages/lib"
        "      pinned-link:"
        "        specifier: 1.0.0"
        "        version: link:../pinned-link"
        ""
        "packages:"
        ""
        "  '@scope/real@1.0.0':"
        "    resolution: {integrity: sha512-AAAA}"
        ""
        "  exact@1.2.3:"
        "    resolution: {integrity: sha512-BBBB}"
        ""
        "  injected@file:packages/injected:"
        "    resolution: {directory: packages/injected, type: directory}"
        "    specifiers: {}"
        ""
        "  lib@file:packages/lib:"
        "    resolution: {directory: packages/lib, type: directory}"
        "    specifiers: {}"
        ""
        "  pinned@3.0.0:"
        "    resolution: {integrity: sha512-EEEE}"
        ""
        "  ranged@1.2.3:"
        "    resolution: {integrity: sha512-CCCC}"
        ""
        "  tool@2.1.0:"
        "    resolution: {integrity: sha512-DDDD}"
        ""
        "snapshots:"
        ""
        "  '@scope/real@1.0.0': {}"
        ""
        "  exact@1.2.3: {}"
        ""
        "  injected@file:packages/injected: {}"
        ""
        "  lib@file:packages/lib: {}"
        ""
        "  pinned@3.0.0: {}"
        ""
        "  ranged@1.2.3: {}"
        ""
        "  tool@2.1.0: {}"
    });
    let (yaml, _) = written_and_read(&lockfile);
    assert!(yaml.contains("\n\t\t\"injected@file:packages/injected\": {},\n"), "{yaml}");
    assert!(!yaml.contains("resolution"), "{yaml}");
    let start = yaml.find("\n\t\"settings\"").expect("a settings section");
    let end = yaml.find("\n\t\"packages\"").expect("a packages section");
    assert_eq!(
        &yaml[start..end],
        text_block_macros::text_block_fnl! {
            ""
            r#"	"settings": {"#
            r#"		"catalogs": {"#
            r#"			"default": {"#
            r#"				"@scope/renamed": "npm:@scope/real@1.0.0","#
            r#"				"pinned": "3.0.0","#
            r#"				"tool": {"#
            r#"					"specifier": "^2.0.0","#
            r#"					"version": "2.1.0","#
            "				},"
            "			},"
            "		},"
            "	},"
            ""
            r#"	"projects": {"#
            r#"		".": {"#
            r#"			"dependencies": {"#
            r#"				"@scope/renamed": "catalog:","#
            r#"				"exact": "1.2.3","#
            r#"				"injected": "workspace:*","#
            r#"				"injected-alias": "workspace:injected@*","#
            r#"				"pinned": "catalog:","#
            r#"				"ranged": {"#
            r#"					"specifier": "^1.0.0","#
            r#"					"version": "1.2.3","#
            "				},"
            r#"				"shared": {"#
            r#"					"specifier": "workspace:*","#
            r#"					"version": "link:../shared","#
            "				},"
            r#"				"tool": "catalog:","#
            "			},"
            "		},"
            ""
            r#"		"packages/app": {"#
            r#"			"dependencies": {"#
            r#"				"lib": {"#
            r#"					"specifier": "file:../lib","#
            r#"					"version": "file:packages/lib","#
            "				},"
            r#"				"pinned-link": {"#
            r#"					"specifier": "1.0.0","#
            r#"					"version": "link:../pinned-link","#
            "				},"
            "			},"
            "		},"
            "	},"
        },
    );
}

/// A lockfile with a boot document keeps it: a YAML document before the
/// main one, which is JSON, as a two-document stream.
#[test]
fn next_format_keeps_the_boot_document() {
    let (yaml, lockfile) = written_and_read(&parse(OPTIONAL_PEER_LOCKFILE));
    let boot = text_block_macros::text_block_fnl! {
        "---"
        "lockfileVersion: '9.0'"
        "importers:"
        "  .:"
        "    configDependencies: {}"
        "packages: {}"
        "snapshots: {}"
        "---"
    };
    let combined = format!("{boot}{yaml}");
    let read = Lockfile::parse(&combined, Path::new("pnpm-lock.yaml"))
        .expect("parse the two documents")
        .expect("the lockfile has content");
    assert_eq!(read, lockfile);
    let dir = tempfile::tempdir().expect("create a temporary directory");
    let path = dir.path().join(Lockfile::FILE_NAME);
    std::fs::write(&path, &combined).expect("write the lockfile");
    lockfile
        .save_to_path(&path, crate::SymlinkedLockfile::Refuse)
        .expect("save over the two documents");
    assert_eq!(std::fs::read_to_string(&path).expect("read the lockfile"), combined);
}

/// A `workspace:` dependency linked to another project is its specifier
/// alone, and the project it links to records its `name`, under which the
/// reader finds the link's target. A link to a path that is no importer
/// writes its version.
#[test]
fn linked_workspace_dependency_is_its_specifier_and_names_its_project() {
    let lockfile = parse(text_block_macros::text_block! {
        "lockfileVersion: '9.0'"
        ""
        "importers:"
        ""
        "  .:"
        "    devDependencies:"
        "      '@scope/a':"
        "        specifier: workspace:*"
        "        version: link:packages/a"
        ""
        "  packages/a: {}"
        ""
        "  packages/b:"
        "    dependencies:"
        "      '@scope/a':"
        "        specifier: workspace:^"
        "        version: link:../a"
        "      a-alias:"
        "        specifier: 'workspace:@scope/a@*'"
        "        version: link:../a"
        "      tool:"
        "        specifier: workspace:*"
        "        version: link:../tool"
    });
    let (yaml, _) = written_and_read(&lockfile);
    let start = yaml.find("\n\t\"projects\"").expect("an importers section");
    assert_eq!(
        &yaml[start..],
        text_block_macros::text_block_fnl! {
            ""
            r#"	"projects": {"#
            r#"		".": {"#
            r#"			"devDependencies": {"#
            r#"				"@scope/a": "workspace:*","#
            "			},"
            "		},"
            ""
            r#"		"packages/a": {"#
            r#"			"name": "@scope/a","#
            "		},"
            ""
            r#"		"packages/b": {"#
            r#"			"dependencies": {"#
            r#"				"@scope/a": "workspace:^","#
            r#"				"a-alias": "workspace:@scope/a@*","#
            r#"				"tool": {"#
            r#"					"specifier": "workspace:*","#
            r#"					"version": "link:../tool","#
            "				},"
            "			},"
            "		},"
            "	},"
            "}"
        },
    );
}

#[test]
fn json_reader_allows_a_trailing_comma_and_keeps_one_in_a_string() {
    let value = crate::json_document::from_json_str::<serde_json::Value>(
        text_block_macros::text_block_fnl! {
            "{"
            r#"	"a": "x,]","#
            r#"	"b": [1, 2,],"#
            r#"	"c": {"d": "\",}",},"#
            "}"
        },
    )
    .expect("parse");
    assert_eq!(value, serde_json::json!({"a": "x,]", "b": [1, 2], "c": {"d": r#"",}"#}}));
}

/// An empty `snapshots` list means the entry's own fields are its one
/// snapshot, as a missing list does.
#[test]
fn an_empty_snapshots_list_is_the_one_snapshot() {
    let text = r#"{"lockfileVersion":"13.0","projects":{".":{"dependencies":{"a":"1.0.0"}}},"packages":{"a@1.0.0":{"integrity":"sha512-AAAA","snapshots":[]}}}"#;
    let lockfile = parse(text);
    let snapshots = lockfile.snapshots.as_ref().expect("snapshots");
    assert_eq!(snapshots.len(), 1);
    assert!(snapshots.contains_key(&"a@1.0.0".parse().expect("key")));
}

/// The version line is read by YAML's rules: the key may be quoted and a
/// comment may follow the value.
#[test]
fn the_yaml_version_line_may_be_quoted_or_commented() {
    use super::parse::declares_next_format;
    assert!(declares_next_format("lockfileVersion: '13.0' # experimental\n\nprojects: {}\n"));
    assert!(declares_next_format("'lockfileVersion': '13.0'\n"));
    assert!(declares_next_format("lockfileVersion: '13.0'\t# a tab before the comment\n"));
    assert!(declares_next_format(r#""lockfileVersion": "13.0""#));
    assert!(!declares_next_format("lockfileVersion: '9.0' # 13.0 later\n"));
    assert!(!declares_next_format("settings:\n  lockfileVersion: '13.0'\n"));
}

/// The section splitter expects pnpm's layout; a document on one line
/// takes the whole-document path.
#[test]
fn json_document_in_another_layout_is_parsed_whole() {
    let text = r#"{"lockfileVersion":"13.0","projects":{".":{"dependencies":{"a":"1.0.0"}}},"packages":{"a@1.0.0":{"integrity":"sha512-AAAA"}}}"#;
    let lockfile = parse(text);
    assert_eq!(lockfile.importers.len(), 1);
    assert_eq!(lockfile.packages.as_ref().map(std::collections::HashMap::len), Some(1));
    let (yaml, _) = written_and_read(&lockfile);
    assert!(
        yaml.contains("\n\t\t\"a@1.0.0\": {\n\t\t\t\"integrity\": \"sha512-AAAA\",\n\t\t},\n"),
        "{yaml}",
    );
}

/// A 9.0 lockfile written as JSON, as a test or a tool may write it, is
/// today's format: JSON is YAML, and the `lockfileVersion` says which
/// format the document is in.
#[test]
fn json_document_with_todays_version_is_todays_format() {
    let text = r#"{"lockfileVersion":"9.0","projects":{".":{"dependencies":{"a":{"specifier":"1.0.0","version":"1.0.0"}}}},"packages":{"a@1.0.0":{"resolution":{"integrity":"sha512-AAAA"}}},"snapshots":{"a@1.0.0":{}}}"#;
    let lockfile = parse(text);
    assert!(!lockfile.is_next_format());
    assert_eq!(lockfile.snapshots.as_ref().map(std::collections::HashMap::len), Some(1));
    let yaml = lockfile.to_yaml_string().expect("render today's format");
    assert!(yaml.contains(r#""lockfileVersion": "9.0""#), "{yaml}");
}

/// A catalog specifier of `npm:` alone, or one whose target starts with a
/// multi-byte character, is rejected rather than sliced through.
#[test]
fn catalog_entry_with_an_odd_npm_alias_is_rejected() {
    for specifier in ["npm:", "npm:é"] {
        let text = format!(
            r#"{{"lockfileVersion": "13.0", "settings": {{"catalogs": {{"default": {{"renamed": "{specifier}"}}}}}}, "projects": {{".": {{}}}}}}"#,
        );
        let error = Lockfile::parse(&text, Path::new("pnpm-lock.yaml"))
            .expect_err("a catalog entry without a version");
        assert!(error.to_string().contains("nothing follows from the specifier"), "{error}");
    }
}

#[test]
fn specifier_alone_that_names_no_version_is_rejected() {
    for specifier in ["^1.0.0", "latest", "*", "npm:foo@^1.0.0"] {
        let projects = format!(
            r#"{{"lockfileVersion": "13.0", "projects": {{".": {{"dependencies": {{"foo": "{specifier}"}}}}}}}}"#,
        );
        let catalogs = format!(
            r#"{{"lockfileVersion": "13.0", "settings": {{"catalogs": {{"default": {{"foo": "{specifier}"}}}}}}, "projects": {{".": {{}}}}}}"#,
        );
        for text in [projects, catalogs] {
            let error = Lockfile::parse(&text, Path::new("pnpm-lock.yaml"))
                .expect_err("a specifier without a version");
            assert!(error.to_string().contains("nothing follows from the specifier"), "{error}");
        }
    }
}

/// A registry entry that records neither a resolution nor an integrity
/// would install without a check, so it is an error rather than a package
/// without metadata.
#[test]
fn registry_entry_without_a_resolution_is_rejected() {
    let text = r#"{"lockfileVersion": "13.0", "projects": {".": {"dependencies": {"foo": "1.0.0"}}}, "packages": {"foo@1.0.0": {}}}"#;
    let error = Lockfile::parse(text, Path::new("pnpm-lock.yaml"))
        .expect_err("an entry without a resolution");
    assert!(error.to_string().contains("records no resolution for foo@1.0.0"), "{error}");
}

/// A catalog entry written as `npm:name`, without a version, implies none.
#[test]
fn catalog_entry_whose_version_does_not_follow_is_rejected() {
    let text = text_block_macros::text_block! {
        "lockfileVersion: '13.0'"
        ""
        "settings:"
        "  catalogs:"
        "    default:"
        "      renamed: npm:real"
        ""
        "importers:"
        ""
        "  .: {}"
    };
    let error = Lockfile::parse(text, Path::new("pnpm-lock.yaml"))
        .expect_err("a catalog entry without a version");
    let message = error.to_string();
    assert!(message.contains("renamed resolves to in the catalog default"), "{message}");
    assert!(message.contains("npm:real"), "{message}");
}

#[test]
fn current_lockfile_stays_suffixed_under_the_next_version() {
    let lockfile = as_next(parse(OPTIONAL_PEER_LOCKFILE));
    let dir = tempfile::tempdir().expect("create a temporary directory");
    lockfile.save_current_to_install_state_dir(dir.path()).expect("save the current lockfile");
    let text = std::fs::read_to_string(dir.path().join(Lockfile::CURRENT_FILE_NAME))
        .expect("read the current lockfile");
    let current: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(current["lockfileVersion"], "13.0");
    assert!(current["snapshots"]["fs-impl@4.8.4(buffer-impl@3.7.1)"].is_object(), "{text}");
    let read = Lockfile::load_current_from_install_state_dir(dir.path())
        .expect("load the current lockfile")
        .expect("the current lockfile has content");
    assert_eq!(read, lockfile);
}

#[test]
fn packages_named_after_metadata_keys_still_render_across_lines() {
    let text = text_block_macros::text_block! {
        "lockfileVersion: '9.0'"
        ""
        "catalogs:"
        "  default:"
        "    engines:"
        "      specifier: ^1.0.0"
        "      version: 1.0.0"
        ""
        "importers:"
        ""
        "  .:"
        "    dependencies:"
        "      os:"
        "        specifier: ^1.0.0"
        "        version: 1.0.0(resolution@1.0.0)"
        "      resolution:"
        "        specifier: ^1.0.0"
        "        version: 1.0.0"
        ""
        "packages:"
        ""
        "  engines@1.0.0:"
        "    resolution: {integrity: sha512-AAAA}"
        ""
        "  os@1.0.0:"
        "    resolution: {integrity: sha512-BBBB}"
        "    engines: {node: '>=18'}"
        "    peerDependencies:"
        "      resolution: ^1.0.0"
        ""
        "  resolution@1.0.0:"
        "    resolution: {integrity: sha512-CCCC}"
        ""
        "snapshots:"
        ""
        "  engines@1.0.0: {}"
        ""
        "  os@1.0.0(resolution@1.0.0):"
        "    dependencies:"
        "      resolution: 1.0.0"
        ""
        "  resolution@1.0.0: {}"
    };
    let (yaml, _) = written_and_read(&parse(text));
    eprintln!("yaml:\n{yaml}");
    assert!(
        yaml.contains("\t\t\t\t\"engines\": {\n\t\t\t\t\t\"specifier\": \"^1.0.0\",\n\t\t\t\t\t\"version\": \"1.0.0\",\n\t\t\t\t},\n"),
        "{yaml}",
    );
    assert!(
        yaml.contains("\t\t\t\t\"os\": {\n\t\t\t\t\t\"specifier\": \"^1.0.0\",\n\t\t\t\t\t\"version\": \"1.0.0\",\n\t\t\t\t},\n"),
        "{yaml}",
    );
    assert!(
        yaml.contains("\t\t\t\t\"resolution\": {\n\t\t\t\t\t\"specifier\": \"^1.0.0\",\n\t\t\t\t\t\"version\": \"1.0.0\",\n\t\t\t\t},\n"),
        "{yaml}",
    );
    assert!(yaml.contains("\t\t\t\"engines\": {\"node\": \">=18\"},\n"), "{yaml}");
}

/// Round-trips every lockfile listed in `PNPM_NEXT_LOCKFILE_CORPUS`,
/// separated by the platform's path separator.
#[test]
#[ignore = "reads lockfiles from outside the repository"]
fn corpus_round_trips() {
    let corpus = std::env::var_os("PNPM_NEXT_LOCKFILE_CORPUS").expect("PNPM_NEXT_LOCKFILE_CORPUS");
    let corpus = std::fs::read_to_string(corpus).expect("read the corpus list");
    let mut failures = Vec::new();
    let mut converted = 0;
    for path in corpus.lines().map(Path::new) {
        let Some((text, lockfile)) = corpus_input(path) else { continue };
        if !parallel_parse_matches_whole(&text, &lockfile) {
            failures.push(format!("{}: the parallel parse differs", path.display()));
        }
        let lockfile = as_next(lockfile);
        let yaml = match lockfile.to_yaml_string() {
            Ok(yaml) => yaml,
            Err(error) => {
                failures.push(format!("{}: {error}", path.display()));
                continue;
            }
        };
        let parsed = Lockfile::parse(&yaml, path).expect("parse the next format").expect("content");
        if parsed == without_unused_packages(lockfile) {
            converted += 1;
        } else {
            failures.push(format!("{}: the next format reads back differently", path.display()));
        }
    }
    eprintln!("converted {converted}, failed {}", failures.len());
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn as_next(mut lockfile: Lockfile) -> Lockfile {
    lockfile.lockfile_version = crate::LockfileVersion::<9>::try_from(crate::ComVer::new(13, 0))
        .expect("the next major is supported");
    lockfile
}

/// Prints parse and render times of both formats for each lockfile in
/// `PNPM_NEXT_LOCKFILE_BENCH`, one path per line. The minimum of the runs.
#[test]
#[ignore = "timing aid"]
fn compare_timings() {
    let list = std::env::var("PNPM_NEXT_LOCKFILE_BENCH").expect("PNPM_NEXT_LOCKFILE_BENCH");
    let list = std::fs::read_to_string(list).expect("read the list");
    let runs = 15;
    let min_of = |work: &dyn Fn()| {
        (0..runs)
            .map(|_| {
                let started = std::time::Instant::now();
                work();
                started.elapsed()
            })
            .min()
            .expect("at least one run")
    };
    for path in list.lines().map(Path::new) {
        let v9_text = std::fs::read_to_string(path).expect("read");
        let v9 = Lockfile::parse(&v9_text, path).expect("parse").expect("content");
        let next = as_next(v9.clone());
        let next_text = next.to_yaml_string().expect("render the next format");
        let parse_v9 = min_of(&|| drop(Lockfile::parse(&v9_text, path)));
        let parse_next = min_of(&|| drop(Lockfile::parse(&next_text, path)));
        let render_v9 = min_of(&|| drop(v9.to_yaml_string()));
        let render_next = min_of(&|| drop(next.to_yaml_string()));
        let snapshots = v9.snapshots.as_ref().map_or(0, std::collections::HashMap::len);
        eprintln!(
            "{}\n  snapshots {snapshots}, bytes v9 {} next {}\n  parse  v9 {parse_v9:?} next {parse_next:?}\n  render v9 {render_v9:?} next {render_next:?}",
            path.display(),
            v9_text.len(),
            next_text.len(),
        );
    }
}

/// A corpus lockfile in today's format, parsed. `None` for a file that
/// cannot be read or parsed, or that is already in the next format.
fn corpus_input(path: &Path) -> Option<(String, Lockfile)> {
    let text = std::fs::read_to_string(path).ok()?;
    if super::parse::declares_next_format(&crate::extract_main_document(&text)) {
        return None;
    }
    let lockfile = Lockfile::parse(&text, path).ok()??;
    Some((text, lockfile))
}

/// Whether `lockfile`, parsed section by section, equals `text` parsed whole.
fn parallel_parse_matches_whole(text: &str, lockfile: &Lockfile) -> bool {
    let whole: Lockfile = serde_saphyr::from_str(&crate::extract_main_document(text))
        .expect("parse the document whole");
    whole.snapshots == lockfile.snapshots
        && whole.importers == lockfile.importers
        && whole.packages == lockfile.packages
        && whole.extra == lockfile.extra
}

/// `lockfile` as the next format can write it back: without the `packages`
/// entries no snapshot uses, and without `deprecated`, which it does not
/// record.
fn without_unused_packages(mut lockfile: Lockfile) -> Lockfile {
    let used: std::collections::HashSet<crate::PackageKey> = lockfile.snapshots
        .iter()
        .flatten()
        .map(|(key, _)| key.without_peer())
        .collect();
    if let Some(packages) = lockfile.packages.as_mut() {
        packages.retain(|key, _| used.contains(key));
        for metadata in packages.values_mut() {
            metadata.deprecated = None;
        }
        // The next format cannot say that a directory package has no
        // metadata: its resolution follows from the key.
        for key in &used {
            let crate::VersionPart::File(directory) = key.suffix.version() else { continue };
            packages
                .entry(key.clone())
                .or_insert_with(|| crate::PackageMetadata {
                    specifiers: None,
                    resolution: crate::LockfileResolution::Directory(crate::DirectoryResolution {
                        directory: directory.clone(),
                    }),
                    version: None,
                    engines: None,
                    cpu: None,
                    os: None,
                    libc: None,
                    deprecated: None,
                    has_bin: None,
                    prepare: None,
                    bundled_dependencies: None,
                    peer_dependencies: None,
                    peer_dependencies_meta: None,
                });
        }
    }
    if lockfile.packages.as_ref().is_some_and(std::collections::HashMap::is_empty) {
        lockfile.packages = None;
    }
    lockfile
}

#[test]
fn directory_specifiers_survive_next_format_round_trip() {
    for specifiers in [
        serde_json::json!({}),
        serde_json::json!({
            "dependencies": { "host": "workspace:../host", "registry": "catalog:" },
            "optionalDependencies": { "extra": "npm:alias@^1" },
            "injected": ["host"]
        }),
    ] {
        let lockfile = parse(&format!(
            "lockfileVersion: '9.0'\nimporters: {{}}\npackages:\n  local@file:../local:\n    resolution: {{type: directory, directory: ../local}}\n    specifiers: {specifiers}\nsnapshots:\n  local@file:../local: {{}}\n",
        ));
        let (written, restored) = written_and_read(&lockfile);
        assert!(!written.contains("specifiers"), "{written}");
        let metadata = restored.packages
            .expect("package entries")
            .remove(&"local@file:../local".parse().expect("package key"))
            .expect("directory entry");
        assert_eq!(
            serde_json::to_value(metadata.specifiers).expect("serialize specifiers"),
            specifiers,
        );
    }
}

/// A declared dependency is its specifier alone when the specifier is also
/// the reference, and a map with the `version` otherwise.
#[test]
fn directory_declarations_fold_into_the_dependencies() {
    let lockfile = parse(text_block_macros::text_block! {
        "lockfileVersion: '9.0'"
        "importers: {}"
        "packages:"
        "  exact@1.0.0:"
        "    resolution: {integrity: sha512-AAAA}"
        "  local@file:local:"
        "    resolution: {type: directory, directory: local}"
        "    specifiers:"
        "      dependencies: {exact: 1.0.0, ranged: ^1.0.0, unlinked: ^3.0.0}"
        "      injected: [unlinked]"
        "  ranged@1.2.0:"
        "    resolution: {integrity: sha512-BBBB}"
        "snapshots:"
        "  exact@1.0.0: {}"
        "  local@file:local:"
        "    dependencies:"
        "      exact: 1.0.0"
        "      ranged: 1.2.0"
        "  ranged@1.2.0: {}"
    });
    let (written, _) = written_and_read(&lockfile);
    let start = written.find(r#""local@file:local""#).expect("the directory entry");
    assert_eq!(
        &written[start..start + written[start..].find("\n\t\t},").expect("the entry's end")],
        text_block_macros::text_block! {
            r#""local@file:local": {"#
            r#"			"dependencies": {"#
            r#"				"exact": "1.0.0","#
            r#"				"ranged": {"#
            r#"					"specifier": "^1.0.0","#
            r#"					"version": "1.2.0","#
            "				},"
            r#"				"unlinked": {"#
            r#"					"specifier": "^3.0.0","#
            r#"					"injected": true,"#
            "				},"
            "			},"
        },
    );
}

#[test]
fn a_directory_without_recorded_inputs_keeps_the_legacy_fallback() {
    for snapshot in ["{}", "{dependencies: {exact: 1.0.0}}"] {
        let lockfile = parse(&format!(
            "lockfileVersion: '9.0'\nimporters: {{}}\npackages:\n  exact@1.0.0:\n    resolution: {{integrity: sha512-AAAA}}\n  local@file:local:\n    resolution: {{type: directory, directory: local}}\nsnapshots:\n  exact@1.0.0: {{}}\n  local@file:local: {snapshot}\n",
        ));
        let (written, restored) = written_and_read(&lockfile);
        assert!(!written.contains("specifier"), "{written}");
        let local = restored.packages
            .expect("package entries")
            .remove(&"local@file:local".parse().expect("package key"))
            .expect("directory entry");
        assert_eq!(local.specifiers, None, "{written}");
    }
}

#[test]
fn converting_a_recorded_directory_to_v9_omits_the_new_fields() {
    let mut lockfile = parse(
        "lockfileVersion: '9.0'\nimporters: {}\npackages:\n  local@file:local:\n    resolution: {type: directory, directory: local}\n    specifiers: {dependencies: {child: '^1'}}\nsnapshots:\n  local@file:local: {}\n",
    );
    let (_, restored) = written_and_read(&lockfile);
    lockfile = restored;
    lockfile.lockfile_version = crate::LockfileFormat::V9.version();
    let written = lockfile.to_yaml_string().expect("write v9 lockfile");
    assert!(!written.contains("specifiers"), "{written}");
}

#[test]
fn nested_peer_references_round_trip_within_the_depth_limit() {
    for depth in [1, 8, 32] {
        written_and_read(&peer_variant_chain(depth));
    }
}

#[test]
fn overly_deep_peer_references_return_a_format_error() {
    let lockfile = as_next(peer_variant_chain(40));
    let error = lockfile
        .to_yaml_string()
        .unwrap_err()
        .to_string();
    assert!(error.contains("32 nested references"), "{error}");
}

#[test]
fn shared_provider_with_unique_and_repeated_versions_round_trips() {
    written_and_read(&shared_provider_layers(&[
        "1.0.0(base@1.0.0)",
        "1.0.0(base@2.0.0)",
        "2.0.0(base@1.0.0)",
    ]));
}

/// Layers that each have `adapter` and all earlier layers as peers, once per
/// `adapter` variant. Expanding every path doubles the size at every layer.
fn shared_provider_layers(adapters: &[&str]) -> Lockfile {
    let mut lockfile = peer_variant_chain(0);
    lockfile.settings.get_or_insert_default().peers_suffix_max_length = Some(1 << 20);
    let packages = lockfile.packages.as_mut().unwrap();
    let snapshots = lockfile.snapshots.as_mut().unwrap();
    let metadata = packages
        .values()
        .next()
        .unwrap()
        .clone();
    packages.clear();
    snapshots.clear();
    let mut insert = |key: &crate::PackageKey, peers: &[crate::PackageKey]| {
        packages.insert(key.without_peer(), metadata.clone());
        let dependencies = peers
            .iter()
            .map(|peer| (peer.name.clone(), crate::SnapshotDepRef::Plain(peer.suffix.clone())))
            .collect();
        snapshots.insert(
            key.clone(),
            crate::SnapshotEntry {
                dependencies: (!peers.is_empty()).then_some(dependencies),
                ..Default::default()
            },
        );
    };
    for adapter in adapters {
        let (_, base) = adapter.split_once('(').unwrap();
        let base = base
            .trim_end_matches(')')
            .parse()
            .unwrap();
        insert(&base, &[]);
        let adapter = format!("adapter@{adapter}").parse().unwrap();
        insert(&adapter, &[base]);
        let mut peers = vec![adapter];
        for level in 10..23 {
            let groups: Vec<_> = peers
                .iter()
                .map(ToString::to_string)
                .collect();
            let groups = groups.join(")(");
            let layer = format!("layer-{level}@1.0.0({groups})").parse().unwrap();
            insert(&layer, &peers);
            peers.push(layer);
        }
    }
    lockfile
}

/// Deploy compares paths without case on Windows, and a lockfile is shared
/// between platforms.
#[test]
fn local_providers_that_differ_in_case_do_not_name_a_snapshot_alone() {
    let mut lockfile = peer_variant_chain(0);
    let metadata = lockfile.packages
        .as_ref()
        .unwrap()
        .values()
        .next()
        .unwrap()
        .clone();
    let mut insert = |key: &str, peers: &[(&str, &str)]| {
        let key: crate::PackageKey = key.parse().unwrap();
        lockfile.packages
            .as_mut()
            .unwrap()
            .insert(key.without_peer(), metadata.clone());
        let dependencies = peers
            .iter()
            .map(|(name, version)| (name.parse().unwrap(), version.parse().unwrap()))
            .collect();
        lockfile.snapshots
            .as_mut()
            .unwrap()
            .insert(
                key,
                crate::SnapshotEntry {
                    dependencies: (!peers.is_empty()).then_some(dependencies),
                    ..Default::default()
                },
            );
    };
    for (major, lib) in [("1", "file:packages/Lib"), ("2", "file:packages/lib")] {
        let leaf = format!("{major}.0.0");
        let adapter = format!("1.0.0(leaf@{leaf})");
        let consumer = format!("1.0.0(adapter@{adapter})(lib@{lib})");
        insert(&format!("lib@{lib}"), &[]);
        insert(&format!("adapter@{adapter}"), &[("leaf", &leaf)]);
        insert(&format!("consumer@{consumer}"), &[("adapter", &adapter), ("lib", lib)]);
        insert(&format!("host@{major}.0.0"), &[("consumer", &consumer)]);
    }
    let sections = as_next(lockfile).to_next_sections().unwrap();
    let snapshots = sections.snapshots.unwrap();
    // The reference that scope already resolves is written without names.
    let named: Vec<_> = ["1", "2"]
        .iter()
        .filter_map(|major| {
            let host = &snapshots[&format!("host@{major}.0.0").parse().unwrap()][0];
            host.dependencies.as_ref().unwrap()[&"consumer".parse().unwrap()].peers()
        })
        .collect();
    dbg!(&named);
    assert!(!named.is_empty());
    assert!(
        named
            .iter()
            .all(|peers| peers.contains_key("adapter")),
    );
}

#[test]
fn round_trip_guard_rejects_changed_transitive_peer_names() {
    let lockfile = parse(OPTIONAL_PEER_LOCKFILE);
    let mut restored = super::RestoredSections {
        importers: lockfile.importers.clone(),
        snapshots: lockfile.snapshots.clone(),
    };
    restored.snapshots
        .as_mut()
        .unwrap()
        .get_mut(&"container@3.2.2(buffer-impl@3.7.1)".parse().unwrap())
        .unwrap()
        .transitive_peer_dependencies = Some(vec!["buffer-impl".to_string()]);
    assert!(super::write::check_round_trip(&lockfile, &restored).is_err());
}

fn peer_variant_chain(depth: usize) -> Lockfile {
    let mut lockfile = parse(OPTIONAL_PEER_LOCKFILE);
    let metadata =
        lockfile.packages.as_ref().unwrap()[&"buffer-impl@3.7.1".parse().unwrap()].clone();
    lockfile.importers.clear();
    let packages = lockfile.packages.as_mut().unwrap();
    let snapshots = lockfile.snapshots.as_mut().unwrap();
    packages.clear();
    snapshots.clear();
    for major in [1, 2] {
        let mut provider: crate::PackageKey = format!("leaf@{major}.0.0").parse().unwrap();
        packages.insert(provider.clone(), metadata.clone());
        snapshots.insert(provider.clone(), crate::SnapshotEntry::default());
        for level in (0..depth).rev() {
            let key: crate::PackageKey =
                format!("layer-{level}@1.0.0({provider})").parse().unwrap();
            packages.insert(key.without_peer(), metadata.clone());
            snapshots.insert(
                key.clone(),
                crate::SnapshotEntry {
                    dependencies: Some(std::collections::HashMap::from([(
                        provider.name.clone(),
                        crate::SnapshotDepRef::Plain(provider.suffix.clone()),
                    )])),
                    ..Default::default()
                },
            );
            provider = key;
        }
    }
    lockfile
}

#[test]
fn peer_cycle_variants_use_consistent_nested_discriminators() {
    let mut lockfile = peer_variant_chain(0);
    let metadata = lockfile.packages
        .as_ref()
        .unwrap()
        .values()
        .next()
        .unwrap()
        .clone();
    for major in [1, 2] {
        for (name, other) in [("alpha", "beta"), ("beta", "alpha")] {
            let key: crate::PackageKey =
                format!("{name}@1.0.0({other}@1.0.0)(leaf@{major}.0.0)").parse().unwrap();
            let provider: crate::PackageKey =
                format!("{other}@1.0.0({name}@1.0.0)(leaf@{major}.0.0)").parse().unwrap();
            lockfile.packages
                .as_mut()
                .unwrap()
                .insert(key.without_peer(), metadata.clone());
            lockfile.snapshots
                .as_mut()
                .unwrap()
                .insert(
                    key.clone(),
                    crate::SnapshotEntry {
                        dependencies: Some(std::collections::HashMap::from([
                            (other.parse().unwrap(), crate::SnapshotDepRef::Plain(provider.suffix)),
                            ("leaf".parse().unwrap(), format!("{major}.0.0").parse().unwrap()),
                        ])),
                        ..Default::default()
                    },
                );
            if name == "alpha" {
                lockfile.importers.insert(
                    format!("project-{major}"),
                    crate::ProjectSnapshot {
                        dependencies: Some(std::collections::HashMap::from([(
                            name.parse().unwrap(),
                            crate::ResolvedDependencySpec {
                                specifier: "1.0.0".to_string(),
                                version: crate::ImporterDepVersion::Regular(key.suffix),
                            },
                        )])),
                        ..Default::default()
                    },
                );
            }
        }
    }
    written_and_read(&lockfile);
}

#[test]
fn hashed_peer_keeps_an_ordinary_alias_as_a_dependency() {
    for (peer_alias, ordinary_alias) in [("provider", "renamed"), ("renamed", "provider")] {
        let suffix =
            crate::PeerBindings::Explicit(vec!["provider@1.0.0".to_string()]).to_suffix(3).unwrap();
        let lockfile = parse(&format!(
            r"lockfileVersion: '9.0'
settings:
  autoInstallPeers: false
  excludeLinksFromLockfile: false
  peersSuffixMaxLength: 3
importers:
  .:
    dependencies:
      consumer:
        specifier: 1.0.0
        version: 1.0.0{suffix}
packages:
  consumer@1.0.0:
    resolution: {{integrity: sha512-AAAA}}
    peerDependencies:
      {peer_alias}: '*'
  provider@1.0.0:
    resolution: {{integrity: sha512-BBBB}}
snapshots:
  consumer@1.0.0{suffix}:
    dependencies:
      {peer_alias}: provider@1.0.0
      {ordinary_alias}: provider@1.0.0
  provider@1.0.0: {{}}
",
        ));
        written_and_read(&lockfile);
    }
}

#[test]
fn hashed_link_peer_round_trips_with_an_unbound_peer_dependency() {
    let suffix = crate::PeerBindings::Explicit(vec!["provider@packages+provider".to_string()])
        .to_suffix(3)
        .unwrap();
    let lockfile = parse(&format!(
        r"lockfileVersion: '9.0'
settings:
  autoInstallPeers: false
  excludeLinksFromLockfile: false
  peersSuffixMaxLength: 3
importers:
  .:
    dependencies:
      consumer:
        specifier: 1.0.0
        version: 1.0.0{suffix}
packages:
  consumer@1.0.0:
    resolution: {{integrity: sha512-AAAA}}
    peerDependencies:
      own: '*'
      provider: '*'
  own@1.0.0:
    resolution: {{integrity: sha512-BBBB}}
snapshots:
  consumer@1.0.0{suffix}:
    dependencies:
      own: 1.0.0
      provider: link:packages/provider
  own@1.0.0: {{}}
",
    ));
    written_and_read(&lockfile);
}

#[test]
fn hashed_transitive_peer_keeps_a_link_provider() {
    let suffix = crate::PeerBindings::Explicit(vec!["provider@packages+provider".to_string()])
        .to_suffix(3)
        .unwrap();
    let lockfile = parse(&format!(
        r"lockfileVersion: '9.0'
settings:
  autoInstallPeers: false
  excludeLinksFromLockfile: false
  peersSuffixMaxLength: 3
importers:
  .:
    dependencies:
      parent:
        specifier: 1.0.0
        version: 1.0.0{suffix}
packages:
  parent@1.0.0:
    resolution: {{integrity: sha512-AAAA}}
  child@1.0.0:
    resolution: {{integrity: sha512-BBBB}}
    peerDependencies:
      provider: '*'
snapshots:
  parent@1.0.0{suffix}:
    dependencies:
      child: 1.0.0{suffix}
    transitivePeerDependencies:
      - provider
  child@1.0.0{suffix}:
    dependencies:
      provider: link:packages/provider
",
    ));
    let (_, restored) = written_and_read(&lockfile);
    written_and_read(&restored);
}

#[test]
fn hashed_transitive_peer_selects_the_bound_branch() {
    for other_reference in ["2.0.0", "link:packages/provider"] {
        let suffix =
            crate::PeerBindings::Explicit(vec!["provider@1.0.0".to_string()]).to_suffix(3).unwrap();
        let other_version = if other_reference.starts_with("link:") {
            "packages+provider"
        } else {
            other_reference
        };
        let other_suffix = crate::PeerBindings::Explicit(vec![format!("provider@{other_version}")])
            .to_suffix(3)
            .unwrap();
        let mut lockfile = parse(&format!(
            r"lockfileVersion: '9.0'
settings:
  autoInstallPeers: false
  excludeLinksFromLockfile: false
  peersSuffixMaxLength: 3
importers:
  .:
    dependencies:
      parent:
        specifier: 1.0.0
        version: 1.0.0{suffix}
packages:
  parent@1.0.0:
    resolution: {{integrity: sha512-AAAA}}
  first@1.0.0:
    resolution: {{integrity: sha512-BBBB}}
    peerDependencies:
      provider: '*'
  second@1.0.0:
    resolution: {{integrity: sha512-CCCC}}
    peerDependencies:
      provider: '*'
  provider@1.0.0:
    resolution: {{integrity: sha512-DDDD}}
  provider@2.0.0:
    resolution: {{integrity: sha512-EEEE}}
snapshots:
  parent@1.0.0{suffix}:
    dependencies:
      first: 1.0.0{suffix}
      second: 1.0.0{other_suffix}
    transitivePeerDependencies:
      - provider
  first@1.0.0{suffix}:
    dependencies:
      provider: 1.0.0
  second@1.0.0{other_suffix}:
    dependencies:
      provider: {other_reference}
  provider@1.0.0: {{}}
  provider@2.0.0: {{}}
",
        ));
        let parent_key = format!("parent@1.0.0{suffix}").parse().unwrap();
        let unbound_branch = format!("second@1.0.0{other_suffix}").parse().unwrap();
        let bound_branch = format!("first@1.0.0{suffix}").parse().unwrap();
        let branches = lockfile.snapshots
            .as_mut()
            .unwrap()
            .get_mut(&parent_key)
            .unwrap()
            .dependencies
            .as_mut()
            .unwrap();
        for (reference, target) in branches
            .values_mut()
            .zip([unbound_branch, bound_branch])
        {
            *reference = crate::SnapshotDepRef::Alias(target);
        }
        written_and_read(&lockfile);
    }
}

#[test]
fn hashed_transitive_peer_distinguishes_provider_peer_bindings() {
    let suffix = |segments| crate::PeerBindings::Explicit(segments).to_suffix(3).unwrap();
    let first_provider = suffix(vec!["nested@1.0.0".to_string()]);
    let second_provider = suffix(vec!["nested@2.0.0".to_string()]);
    let first = suffix(vec![format!("provider@1.0.0{first_provider}")]);
    let second = suffix(vec![format!("provider@1.0.0{second_provider}")]);
    let mut lockfile = parse(&format!(
        r"lockfileVersion: '9.0'
settings:
  autoInstallPeers: false
  excludeLinksFromLockfile: false
  peersSuffixMaxLength: 3
importers:
  .:
    dependencies:
      parent:
        specifier: 1.0.0
        version: 1.0.0{first}
packages:
  parent@1.0.0:
    resolution: {{integrity: sha512-AAAA}}
  child@1.0.0:
    resolution: {{integrity: sha512-BBBB}}
    peerDependencies:
      provider: '*'
  provider@1.0.0:
    resolution: {{integrity: sha512-CCCC}}
    peerDependencies:
      nested: '*'
  nested@1.0.0:
    resolution: {{integrity: sha512-DDDD}}
  nested@2.0.0:
    resolution: {{integrity: sha512-EEEE}}
snapshots:
  parent@1.0.0{first}:
    dependencies:
      first: child@1.0.0{first}
      second: child@1.0.0{second}
    transitivePeerDependencies: [provider]
  child@1.0.0{first}:
    dependencies:
      provider: 1.0.0{first_provider}
  child@1.0.0{second}:
    dependencies:
      provider: 1.0.0{second_provider}
  provider@1.0.0{first_provider}:
    dependencies:
      nested: 1.0.0
  provider@1.0.0{second_provider}:
    dependencies:
      nested: 2.0.0
  nested@1.0.0: {{}}
  nested@2.0.0: {{}}
",
    ));
    let parent = format!("parent@1.0.0{first}").parse().unwrap();
    let branches = lockfile.snapshots
        .as_mut()
        .unwrap()
        .get_mut(&parent)
        .unwrap()
        .dependencies
        .as_mut()
        .unwrap();
    for (reference, target) in branches
        .values_mut()
        .zip([second, first])
    {
        *reference = crate::SnapshotDepRef::Alias(format!("child@1.0.0{target}").parse().unwrap());
    }
    written_and_read(&lockfile);
}

#[test]
fn mixed_hashed_peer_groups_with_many_providers_round_trip() {
    let hashed = |segment| crate::PeerBindings::Explicit(vec![segment]).to_suffix(3).unwrap();
    let nested = hashed("nested@1.0.0".to_string());
    let cycle = hashed("root@1.0.0".to_string());
    let groups = (0..8)
        .map(|index| {
            if index == 7 {
                format!("provider-{index}@1.0.0")
            } else {
                format!("provider-{index}@1.0.0{nested}")
            }
        })
        .collect();
    let suffix = crate::PeerBindings::Explicit(groups).to_suffix(3).unwrap();
    let mut declarations = String::new();
    let mut dependencies = String::new();
    let mut packages = String::new();
    let mut snapshots = String::new();
    for index in 0..8 {
        let (peer, version, provider_suffix) = if index == 7 {
            ("root", format!("1.0.0{suffix}"), &cycle)
        } else {
            ("nested", "1.0.0".to_string(), &nested)
        };
        writeln!(declarations, "      provider-{index}: '*'").unwrap();
        writeln!(dependencies, "      provider-{index}: 1.0.0{provider_suffix}").unwrap();
        write!(
            packages,
            r"  provider-{index}@1.0.0:
    resolution: {{integrity: sha512-BBBB}}
    peerDependencies:
      {peer}: '*'
",
        )
        .unwrap();
        write!(
            snapshots,
            r"  provider-{index}@1.0.0{provider_suffix}:
    dependencies:
      {peer}: {version}
",
        )
        .unwrap();
    }
    let lockfile = parse(&format!(
        r"lockfileVersion: '9.0'
settings:
  autoInstallPeers: false
  excludeLinksFromLockfile: false
  peersSuffixMaxLength: 3
importers:
  .:
    dependencies:
      root:
        specifier: 1.0.0
        version: 1.0.0{suffix}
packages:
  root@1.0.0:
    resolution: {{integrity: sha512-AAAA}}
    peerDependencies:
{declarations}      own: '*'
{packages}  own@1.0.0:
    resolution: {{integrity: sha512-CCCC}}
  nested@1.0.0:
    resolution: {{integrity: sha512-DDDD}}
snapshots:
  root@1.0.0{suffix}:
    dependencies:
{dependencies}      own: 1.0.0
{snapshots}  own@1.0.0: {{}}
  nested@1.0.0: {{}}
",
    ));
    written_and_read(&lockfile);
}

#[test]
fn recorded_peers_do_not_require_hashed_subset_recovery() {
    for bound_count in 0..=14 {
        let lockfile = lockfile_with_recorded_peers(bound_count);
        let key = lockfile.snapshots
            .as_ref()
            .unwrap()
            .keys()
            .find(|key| key.name.to_string() == "consumer")
            .unwrap();
        assert_eq!(crate::BoundProviders::from_key(key).is_hashed(), bound_count != 0);
        let bindings = crate::BoundProviders::of_snapshot((&lockfile).into(), key);
        assert!(!bindings.is_hashed());
        for index in 0..14 {
            let provider = format!("provider-{index:02}@1.0.0").parse().unwrap();
            assert_eq!(bindings.binds(&provider), index < bound_count);
        }
        written_and_read(&lockfile);
    }
}

fn lockfile_with_recorded_peers(bound_count: usize) -> Lockfile {
    let mut peers = serde_json::Map::new();
    let mut dependencies = serde_json::Map::new();
    let mut packages = serde_json::Map::new();
    let mut root_dependencies =
        serde_json::Map::from_iter([("consumer".to_string(), serde_json::json!("1.0.0"))]);
    for index in 0..14 {
        let name = format!("provider-{index:02}");
        packages.insert(
            format!("{name}@1.0.0"),
            serde_json::json!({
                "resolution": {"tarball": format!("https://example.org/{name}.tgz")},
            }),
        );
        if index < bound_count {
            root_dependencies.insert(name.clone(), serde_json::json!("1.0.0"));
            peers.insert(name, serde_json::json!({"specifier": "*", "version": "1.0.0"}));
        } else {
            peers.insert(name.clone(), serde_json::json!("*"));
            dependencies.insert(name, serde_json::json!("1.0.0"));
        }
    }
    packages.insert(
        "consumer@1.0.0".to_string(),
        serde_json::json!({
            "resolution": {"tarball": "https://example.org/consumer.tgz"},
            "peerDependencies": peers, "dependencies": dependencies,
        }),
    );
    let document = serde_json::json!({
        "lockfileVersion": "13.0",
        "settings": {"autoInstallPeers": false, "excludeLinksFromLockfile": false, "peersSuffixMaxLength": 3},
        "projects": {".": {"dependencies": root_dependencies}},
        "packages": packages,
    });
    parse(&document.to_string())
}

/// Only the `injected` and `optional` flags of `dependenciesMeta` are
/// written, on the dependencies they mark.
#[test]
fn importer_dependencies_meta_becomes_injected_flags() {
    let mut lockfile = parse(text_block_macros::text_block! {
        "lockfileVersion: '9.0'"
        "importers:"
        "  .:"
        "    dependencies:"
        "      injected:"
        "        specifier: workspace:*"
        "        version: file:packages/injected"
        "      linked:"
        "        specifier: workspace:*"
        "        version: link:packages/linked"
        "    dependenciesMeta:"
        "      injected: {injected: true, other: 1}"
        "      linked: {injected: false}"
        "      undeclared: {injected: true}"
        "packages:"
        "  injected@file:packages/injected:"
        "    resolution: {directory: packages/injected, type: directory}"
        "    specifiers: {}"
        "snapshots:"
        "  injected@file:packages/injected: {}"
    });
    lockfile = as_next(lockfile);
    let written = lockfile.to_yaml_string().expect("render the next format");
    assert!(!written.contains("dependenciesMeta"), "{written}");
    assert!(
        written.contains(text_block_macros::text_block! {
            r#"				"injected": {"#
            r#"					"specifier": "workspace:*","#
            r#"					"injected": true,"#
            "				},"
        }),
        "{written}",
    );
    let read = Lockfile::parse(&written, Path::new("pnpm-lock.yaml"))
        .expect("parse the next format")
        .expect("the lockfile has content");
    assert_eq!(
        read.importers["."].dependencies_meta,
        Some(serde_json::json!({ "injected": { "injected": true } })),
    );
}

#[test]
fn importer_dependencies_meta_becomes_optional_flags() {
    let mut lockfile = parse(text_block_macros::text_block! {
        "lockfileVersion: '9.0'"
        "importers:"
        "  .:"
        "    devDependencies:"
        "      tool:"
        "        specifier: 1.0.0"
        "        version: 1.0.0"
        "      required:"
        "        specifier: ^1.0.0"
        "        version: 1.0.0"
        "    dependenciesMeta:"
        "      tool: {optional: true}"
        "      required: {optional: false}"
        "packages:"
        "  tool@1.0.0:"
        "    resolution: {integrity: sha512-AAAA}"
        "  required@1.0.0:"
        "    resolution: {integrity: sha512-BBBB}"
        "snapshots:"
        "  tool@1.0.0:"
        "    optional: true"
        "  required@1.0.0: {}"
    });
    lockfile = as_next(lockfile);
    let written = lockfile.to_yaml_string().expect("render the next format");
    assert!(
        written.contains(text_block_macros::text_block! {
            r#"				"tool": {"#
            r#"					"specifier": "1.0.0","#
            r#"					"optional": true,"#
            "				},"
        }),
        "{written}",
    );
    let read = Lockfile::parse(&written, Path::new("pnpm-lock.yaml"))
        .expect("parse the next format")
        .expect("the lockfile has content");
    assert_eq!(
        read.importers["."].dependencies_meta,
        Some(serde_json::json!({ "tool": { "optional": true } })),
    );
}

#[test]
fn importer_dependencies_meta_keeps_the_tool_flag() {
    let lockfile = parse(text_block_macros::text_block! {
        "lockfileVersion: '9.0'"
        "importers:"
        "  .:"
        "    devDependencies:"
        "      cli:"
        "        specifier: 1.0.0"
        "        version: 1.0.0"
        "      lib:"
        "        specifier: ^1.0.0"
        "        version: 1.0.0"
        "    dependenciesMeta:"
        "      cli: {tool: true}"
        "packages:"
        "  cli@1.0.0:"
        "    resolution: {integrity: sha512-AAAA}"
        "  lib@1.0.0:"
        "    resolution: {integrity: sha512-BBBB}"
        "snapshots:"
        "  cli@1.0.0: {}"
        "  lib@1.0.0: {}"
    });
    let written = as_next(lockfile).to_yaml_string().expect("render the next format");
    let read = Lockfile::parse(&written, Path::new("pnpm-lock.yaml"))
        .expect("parse the next format")
        .expect("the lockfile has content");
    assert_eq!(
        read.importers["."].dependencies_meta,
        Some(serde_json::json!({ "cli": { "tool": true } })),
        "{written}",
    );
}

/// The peer `compiler` is bound to `compiler-next`, installed under the alias
/// `compiler`, while the peer `native` is bound to the package `compiler`.
/// `native` is the own peer of `consumer` or a peer bound below it.
#[test]
fn transitive_peer_named_like_the_provider_of_another_peer_round_trips() {
    for (native_range, consumer_entry) in [
        ("", "    transitivePeerDependencies:\n      - compiler\n      - native"),
        (
            "\n      native: '*'",
            "      native: compiler@7.0.0\n    transitivePeerDependencies:\n      - compiler",
        ),
    ] {
        let lockfile = parse(&format!(
            r"lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      compiler:
        specifier: npm:compiler-next@6.0.0
        version: compiler-next@6.0.0
      consumer:
        specifier: 1.0.0
        version: 1.0.0(compiler-next@6.0.0)(compiler@7.0.0)
      native:
        specifier: npm:compiler@7.0.0
        version: compiler@7.0.0
packages:
  compiler-next@6.0.0:
    resolution: {{integrity: sha512-AAAA}}
  compiler@7.0.0:
    resolution: {{integrity: sha512-BBBB}}
  consumer@1.0.0:
    resolution: {{integrity: sha512-CCCC}}
    peerDependencies:{native_range}
  parser@1.0.0:
    resolution: {{integrity: sha512-DDDD}}
    peerDependencies:
      compiler: '*'
      native: '*'
snapshots:
  compiler-next@6.0.0: {{}}
  compiler@7.0.0: {{}}
  consumer@1.0.0(compiler-next@6.0.0)(compiler@7.0.0):
    dependencies:
      parser: 1.0.0(compiler-next@6.0.0)(compiler@7.0.0)
{consumer_entry}
  parser@1.0.0(compiler-next@6.0.0)(compiler@7.0.0):
    dependencies:
      compiler: compiler-next@6.0.0
      native: compiler@7.0.0
",
        ));
        written_and_read(&lockfile);
    }
}

/// `wrapper` and `hub` depend on each other, so a walk that starts at `hub`
/// can reach `wrapper` before it reaches `parser`, the only package that
/// links the peers. Each parse orders the maps differently.
#[test]
fn aliased_transitive_peer_round_trips_through_a_dependency_cycle() {
    let suffix = "(compiler-next@6.0.0)(compiler@7.0.0)";
    let yaml = format!(
        r"lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      compiler:
        specifier: npm:compiler-next@6.0.0
        version: compiler-next@6.0.0
      consumer:
        specifier: 1.0.0
        version: 1.0.0{suffix}
      native:
        specifier: npm:compiler@7.0.0
        version: compiler@7.0.0
packages:
  compiler-next@6.0.0:
    resolution: {{integrity: sha512-AAAA}}
  compiler@7.0.0:
    resolution: {{integrity: sha512-BBBB}}
  consumer@1.0.0:
    resolution: {{integrity: sha512-CCCC}}
  hub@1.0.0:
    resolution: {{integrity: sha512-DDDD}}
  parser@1.0.0:
    resolution: {{integrity: sha512-EEEE}}
    peerDependencies:
      compiler: '*'
      native: '*'
  wrapper@1.0.0:
    resolution: {{integrity: sha512-FFFF}}
snapshots:
  compiler-next@6.0.0: {{}}
  compiler@7.0.0: {{}}
  consumer@1.0.0{suffix}:
    dependencies:
      wrapper: 1.0.0{suffix}
    transitivePeerDependencies:
      - compiler
      - native
  hub@1.0.0{suffix}:
    dependencies:
      parser: 1.0.0{suffix}
      wrapper: 1.0.0{suffix}
    transitivePeerDependencies:
      - compiler
      - native
  parser@1.0.0{suffix}:
    dependencies:
      compiler: compiler-next@6.0.0
      native: compiler@7.0.0
  wrapper@1.0.0{suffix}:
    dependencies:
      hub: 1.0.0{suffix}
    transitivePeerDependencies:
      - compiler
      - native
",
    );
    for _ in 0..32 {
        written_and_read(&parse(&yaml));
    }
}

#[test]
fn ordinary_alias_of_a_peer_provider_round_trips() {
    for alias_version in ["1.0.0", "2.0.0"] {
        let lockfile = parse(&format!(
            r"lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      provider:
        specifier: 1.0.0
        version: 1.0.0
      wrapper:
        specifier: 1.0.0
        version: 1.0.0(provider@1.0.0)
packages:
  provider@1.0.0:
    resolution: {{integrity: sha512-AAAA}}
  provider@2.0.0:
    resolution: {{integrity: sha512-DDDD}}
  consumer@1.0.0:
    resolution: {{integrity: sha512-BBBB}}
    peerDependencies:
      provider: '*'
  wrapper@1.0.0:
    resolution: {{integrity: sha512-CCCC}}
snapshots:
  provider@1.0.0: {{}}
  provider@2.0.0: {{}}
  consumer@1.0.0(provider@1.0.0):
    dependencies:
      provider: 1.0.0
      provider-copy: provider@{alias_version}
  wrapper@1.0.0(provider@1.0.0):
    dependencies:
      consumer: 1.0.0(provider@1.0.0)
      provider-copy: provider@{alias_version}
    transitivePeerDependencies:
      - provider
",
        ));
        written_and_read(&lockfile);
    }
}

const RUNTIME_LOCKFILE: &str = text_block_macros::text_block! {
    "lockfileVersion: '9.0'"
    ""
    "importers:"
    ""
    "  .:"
    "    devDependencies:"
    "      node:"
    "        specifier: runtime:^22.0.0"
    "        version: runtime:22.0.0"
    ""
    "packages:"
    ""
    "  node@runtime:22.0.0:"
    "    hasBin: true"
    "    resolution:"
    "      type: binary"
    "      url: https://nodejs.org/dist/v22.0.0/node-v22.0.0-linux-x64.tar.gz"
    "      integrity: sha512-gf6ZldcfCDyNXPRiW3lQjEP1Z9rrUM/4Cn7BZbv3SdTA82zxWRP8OmLwvGR974uuENhGCFgFdN11z3n1Ofpprg=="
    "      bin: bin/node"
    "      archive: tarball"
    ""
    "snapshots:"
    ""
    "  node@runtime:22.0.0: {}"
};

/// The next lockfile major spells a tool's keys and references `tool:`. The
/// v9 format keeps `runtime:`. Both read either spelling.
#[test]
fn next_format_writes_tool_keys_and_reads_both_spellings() {
    let lockfile = parse(RUNTIME_LOCKFILE);
    let tool_spelling = |text: &str| {
        text.replace("node@runtime:", "node@tool:").replace("version: runtime:", "version: tool:")
    };
    assert_eq!(parse(&tool_spelling(RUNTIME_LOCKFILE)), lockfile);
    let v9_text = lockfile.to_yaml_string().expect("render the v9 format");
    assert_eq!(v9_text.matches(r#""node@runtime:22.0.0""#).count(), 2, "{v9_text}");
    assert!(!v9_text.contains("tool:"), "{v9_text}");

    let (next_text, _) = written_and_read(&lockfile);
    for spelled in
        [r#""node@tool:22.0.0""#, r#""version": "tool:22.0.0""#, r#""specifier": "tool:^22.0.0""#]
    {
        assert!(next_text.contains(spelled), "{next_text}");
    }
    assert!(!next_text.contains("runtime:"), "{next_text}");

    let next = as_next(lockfile);
    assert_eq!(parse(&next_text), next);
    assert_eq!(parse(&next_text.replace("tool:", "runtime:")), next);
}

/// An exact tool specifier is written without its version as `tool:`,
/// whichever way the manifest spells it, and reads back as `runtime:`.
#[test]
fn next_format_writes_an_exact_tool_specifier_without_its_version() {
    let exact = RUNTIME_LOCKFILE.replace("specifier: runtime:^22.0.0", "specifier: runtime:22.0.0");
    let (text, restored) = written_and_read(&parse(&exact));
    assert!(text.contains(r#""node": "tool:22.0.0""#), "{text}");
    assert!(!text.contains("runtime:"), "{text}");
    assert_eq!(restored.to_yaml_string().expect("render the next format"), text);

    let tool_spelled = parse(&exact.replace("specifier: runtime:", "specifier: tool:"));
    assert_eq!(as_next(tool_spelled).to_yaml_string().expect("render the next format"), text);

    let optional = exact.replace(
        "    devDependencies:",
        "    dependenciesMeta:\n      node:\n        optional: true\n    devDependencies:",
    );
    let (text, restored) = written_and_read(&parse(&optional));
    assert!(text.contains(r#""specifier": "tool:22.0.0""#), "{text}");
    assert!(text.contains(r#""optional": true"#), "{text}");
    assert!(!text.contains(r#""version": "tool:"#), "{text}");
    assert!(!text.contains("runtime:"), "{text}");
    assert_eq!(restored.to_yaml_string().expect("render the next format"), text);
}

/// A crate tool's entry records its integrity alone: the `crate:` key says
/// what the integrity is of.
#[test]
fn crate_tool_entry_is_its_integrity_alone() {
    let lockfile = parse(text_block_macros::text_block! {
        "lockfileVersion: '9.0'"
        ""
        "importers:"
        ""
        "  .:"
        "    devDependencies:"
        "      fake-tool:"
        "        specifier: crate:fake-tool@1"
        "        version: crate:1.0.0"
        ""
        "packages:"
        ""
        "  fake-tool@crate:1.0.0:"
        "    resolution: {integrity: sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=, type: crate}"
        "    hasBin: true"
        ""
        "snapshots:"
        ""
        "  fake-tool@crate:1.0.0: {}"
    });
    let (written, restored) = written_and_read(&lockfile);
    assert!(!written.contains("resolution"), "{written}");
    assert!(!written.contains(r#""type""#), "{written}");
    assert!(written.contains("sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU="), "{written}");
    assert_eq!(restored.packages, lockfile.packages);
}

const RUNTIME_INTEGRITY: &str = "sha512-gf6ZldcfCDyNXPRiW3lQjEP1Z9rrUM/4Cn7BZbv3SdTA82zxWRP8OmLwvGR974uuENhGCFgFdN11z3n1Ofpprg==";

fn runtime_entry_integrity() -> String {
    ["\t\t\t", &format!(r#""integrity": "{RUNTIME_INTEGRITY}","#), "\n"].concat()
}

#[test]
fn binary_entry_records_its_integrity_at_the_top() {
    let lockfile = parse(RUNTIME_LOCKFILE);
    let (written, restored) = written_and_read(&lockfile);
    let entry_integrity = runtime_entry_integrity();
    assert!(written.contains(&entry_integrity), "{written}");
    assert_eq!(written.matches(RUNTIME_INTEGRITY).count(), 1, "{written}");
    assert_eq!(restored.packages, lockfile.packages);
}

#[test]
fn binary_with_its_integrity_in_the_resolution_is_read() {
    let lockfile = parse(RUNTIME_LOCKFILE);
    let (written, _) = written_and_read(&lockfile);
    let nested = written
        .replace(&runtime_entry_integrity(), "")
        .replace(
            r#""type": "binary","#,
            &format!(r#""type": "binary", "integrity": "{RUNTIME_INTEGRITY}","#),
        );
    assert_ne!(nested, written);
    assert_eq!(parse(&nested).packages, as_next(lockfile).packages);
}

/// A binary without an integrity anywhere would install without a check.
#[test]
fn binary_without_an_integrity_is_rejected() {
    let (written, _) = written_and_read(&parse(RUNTIME_LOCKFILE));
    let unpinned = written.replace(&runtime_entry_integrity(), "");
    assert_ne!(unpinned, written);
    let error = Lockfile::parse(&unpinned, Path::new("pnpm-lock.yaml"))
        .expect_err("a binary without an integrity");
    assert!(error.to_string().contains("records no integrity for node@runtime:22.0.0"), "{error}");
}

const VARIATIONS_LOCKFILE: &str = text_block_macros::text_block! {
    "lockfileVersion: '9.0'"
    ""
    "importers:"
    ""
    "  .:"
    "    devDependencies:"
    "      node:"
    "        specifier: runtime:^22.0.0"
    "        version: runtime:22.0.0"
    ""
    "packages:"
    ""
    "  node@runtime:22.0.0:"
    "    hasBin: true"
    "    resolution:"
    "      type: variations"
    "      variants:"
    "        - resolution:"
    "            type: binary"
    "            url: https://nodejs.org/dist/v22.0.0/node-v22.0.0-linux-x64.tar.gz"
    "            integrity: sha512-AAAA"
    "            bin: bin/node"
    "            archive: tarball"
    "          targets:"
    "            - os: linux"
    "              cpu: x64"
    "        - resolution:"
    "            type: binary"
    "            url: https://nodejs.org/dist/v22.0.0/node-v22.0.0-win-x64.zip"
    "            integrity: sha512-BBBB"
    "            bin: node.exe"
    "            archive: zip"
    "            prefix: node-v22.0.0-win-x64"
    "          targets:"
    "            - os: win32"
    "              cpu: x64"
    ""
    "snapshots:"
    ""
    "  node@runtime:22.0.0: {}"
};

fn written_variants(written: &str) -> Vec<serde_json::Value> {
    let document = crate::json_document::from_json_str::<serde_json::Value>(written)
        .expect("parse the written lockfile");
    let variants = &document["packages"]["node@tool:22.0.0"]["resolution"]["variants"];
    variants
        .as_array()
        .expect("variants")
        .clone()
}

#[test]
fn variant_records_its_integrity_beside_its_resolution() {
    let lockfile = parse(VARIATIONS_LOCKFILE);
    let (written, restored) = written_and_read(&lockfile);
    assert!(!written.contains("\n\t\t\t\"integrity\""), "{written}");
    let integrities: Vec<_> = written_variants(&written)
        .iter()
        .map(|variant| {
            assert_eq!(variant["resolution"].get("integrity"), None, "{written}");
            variant["integrity"].clone()
        })
        .collect();
    assert_eq!(integrities, ["sha512-AAAA", "sha512-BBBB"]);
    assert_eq!(restored.packages, lockfile.packages);
}

#[test]
fn variant_with_its_integrity_in_the_resolution_is_read() {
    let lockfile = parse(VARIATIONS_LOCKFILE);
    let (written, _) = written_and_read(&lockfile);
    let mut document = crate::json_document::from_json_str::<serde_json::Value>(&written)
        .expect("parse the written lockfile");
    let variants = document["packages"]["node@tool:22.0.0"]["resolution"]["variants"]
        .as_array_mut()
        .expect("variants");
    for variant in variants {
        let variant = variant.as_object_mut().expect("a variant");
        let integrity = variant.remove("integrity").expect("an integrity");
        variant["resolution"]["integrity"] = integrity;
    }
    assert_eq!(parse(&document.to_string()).packages, as_next(lockfile).packages);
}

const REVISION_LOCKFILE: &str = text_block_macros::text_block! {
    "lockfileVersion: '9.0'"
    ""
    "importers:"
    ""
    "  .:"
    "    dependencies:"
    "      bar:"
    "        specifier: https://example.com/bar-1.0.0.tgz"
    "        version: https://example.com/bar-1.0.0.tgz"
    "      foo:"
    "        specifier: 1.0.0"
    "        version: 1.0.0"
    ""
    "packages:"
    ""
    "  bar@https://example.com/bar-1.0.0.tgz:"
    "    resolution: {integrity: sha512-BBBB, revision: 3, tarball: https://example.com/bar-1.0.0.tgz}"
    "    version: 1.0.0"
    ""
    "  foo@1.0.0:"
    "    resolution: {integrity: sha512-AAAA, revision: 2}"
    ""
    "snapshots:"
    ""
    "  bar@https://example.com/bar-1.0.0.tgz: {}"
    ""
    "  foo@1.0.0: {}"
};

const TARBALL_KEY: &str = "bar@https://example.com/bar-1.0.0.tgz";

fn written_document(lockfile: &str) -> serde_json::Value {
    let (written, _) = written_and_read(&parse(lockfile));
    crate::json_document::from_json_str::<serde_json::Value>(&written)
        .expect("parse the written lockfile")
}

fn parse_error(document: &serde_json::Value) -> String {
    Lockfile::parse(&document.to_string(), Path::new("pnpm-lock.yaml"))
        .expect_err("an invalid entry")
        .to_string()
}

#[test]
fn registry_entry_records_its_revision_at_the_top() {
    let document = written_document(REVISION_LOCKFILE);
    assert_eq!(
        document["packages"]["foo@1.0.0"],
        serde_json::json!({"integrity": "sha512-AAAA", "revision": 2}),
    );
}

#[test]
fn tarball_entry_records_its_revision_at_the_top() {
    let document = written_document(REVISION_LOCKFILE);
    let entry = &document["packages"][TARBALL_KEY];
    assert_eq!(
        entry["resolution"],
        serde_json::json!({"tarball": "https://example.com/bar-1.0.0.tgz"}),
    );
    assert_eq!(entry["integrity"], "sha512-BBBB");
    assert_eq!(entry["revision"], 3);
}

#[test]
fn revision_in_the_resolution_is_read() {
    let lockfile = parse(REVISION_LOCKFILE);
    let mut document = written_document(REVISION_LOCKFILE);
    document["packages"]["foo@1.0.0"] =
        serde_json::json!({"resolution": {"integrity": "sha512-AAAA", "revision": 2}});
    let tarball = document["packages"][TARBALL_KEY].as_object_mut().expect("an entry");
    let revision = tarball.remove("revision").expect("a revision");
    tarball["resolution"]["revision"] = revision;
    assert_eq!(parse(&document.to_string()).packages, as_next(lockfile).packages);
}

#[test]
fn integrity_that_differs_from_the_resolution_is_rejected() {
    let mut document = written_document(REVISION_LOCKFILE);
    document["packages"][TARBALL_KEY]["resolution"]["integrity"] = "sha512-CCCC".into();
    let error = parse_error(&document);
    assert!(
        error.contains(&format!("two different values of integrity for {TARBALL_KEY}")),
        "{error}",
    );
}

/// A revision beside a resolution that has none would be dropped.
#[test]
fn revision_beside_a_binary_is_rejected() {
    let mut document = written_document(RUNTIME_LOCKFILE);
    let entry = document["packages"].get_mut("node@tool:22.0.0").expect("the written binary entry");
    entry["revision"] = 1.into();
    let error = parse_error(&document);
    assert!(error.contains("records a revision for node@runtime:22.0.0"), "{error}");
}

const CRATE_LOCKFILE: &str = text_block_macros::text_block! {
    "lockfileVersion: '9.0'"
    ""
    "importers:"
    ""
    "  .:"
    "    dependencies:"
    "      fake-tool:"
    "        specifier: 1.0.0"
    "        version: 1.0.0"
    ""
    "packages:"
    ""
    "  fake-tool@1.0.0:"
    "    resolution: {integrity: sha512-AAAA, type: crate}"
    ""
    "snapshots:"
    ""
    "  fake-tool@1.0.0: {}"
};

/// A crate resolution under a key that does not say it is a crate's.
#[test]
fn crate_entry_records_its_integrity_at_the_top() {
    let mut document = written_document(CRATE_LOCKFILE);
    let entry = &mut document["packages"]["fake-tool@1.0.0"];
    assert_eq!(
        *entry,
        serde_json::json!({"resolution": {"type": "crate"}, "integrity": "sha512-AAAA"}),
    );
    *entry = serde_json::json!({"resolution": {"type": "crate", "integrity": "sha512-AAAA"}});
    assert_eq!(parse(&document.to_string()).packages, as_next(parse(CRATE_LOCKFILE)).packages);
}

/// A nested field of a crate resolution is read whole, never dropped.
#[test]
fn crate_resolution_with_an_unknown_nested_field_is_rejected() {
    let mut document = written_document(CRATE_LOCKFILE);
    document["packages"]["fake-tool@1.0.0"]["resolution"] =
        serde_json::json!({"type": "crate", "integrity": "sha512-BBBB", "revision": 1});
    Lockfile::parse(&document.to_string(), Path::new("pnpm-lock.yaml"))
        .expect_err("a crate resolution with a revision");
}

/// A `crate:` key reads an entry without a resolution as a crate's, so a
/// registry resolution under one keeps its resolution.
#[test]
fn registry_resolution_under_a_crate_key_round_trips() {
    let lockfile = parse(text_block_macros::text_block! {
        "lockfileVersion: '9.0'"
        ""
        "importers:"
        ""
        "  .:"
        "    devDependencies:"
        "      fake-tool:"
        "        specifier: crate:fake-tool@1"
        "        version: crate:1.0.0"
        ""
        "packages:"
        ""
        "  fake-tool@crate:1.0.0:"
        "    resolution: {integrity: sha512-AAAA, revision: 2}"
        ""
        "snapshots:"
        ""
        "  fake-tool@crate:1.0.0: {}"
    });
    let (_, restored) = written_and_read(&lockfile);
    assert_eq!(restored.packages, lockfile.packages);
}
