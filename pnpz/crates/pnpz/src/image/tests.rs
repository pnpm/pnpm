use super::{
    Config,
    Image,
    Layer,
    MAX_STORE_LAYERS,
    loader_link,
    reference,
    store_layers,
};
use crate::{
    lockfile::{
        Closure,
        LockedPath,
    },
    store::Store,
};
use pnpz_nix_store::{
    NarHash,
    StorePath,
};
use pretty_assertions::assert_eq;
use serde_json::{
    Value,
    json,
};
use sha2::{
    Digest as _,
    Sha256,
};
use std::{
    fs,
    io::Read as _,
    os::unix::fs::{
        PermissionsExt as _,
        symlink,
    },
    path::Path,
};
use tar::{
    Archive,
    EntryType,
};
use tempfile::TempDir;

fn path(name: &str) -> StorePath {
    StorePath::from_base_name(&format!("1q8w6gl1ll0mwfkqc3c2yx005s6wwfrl-{name}")).unwrap()
}

fn closure(entries: &[(&str, &[&str])]) -> Closure {
    entries
        .iter()
        .map(|(name, references)| {
            let locked = LockedPath {
                nar_hash: NarHash::parse("sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=")
                    .unwrap(),
                nar_size: 120,
                references: references
                    .iter()
                    .copied()
                    .map(path)
                    .collect(),
            };
            (path(name), locked)
        })
        .collect()
}

/// `(path, type, mode, contents or link target)` of every entry of a tar.
fn entries(archive: &[u8]) -> Vec<(String, EntryType, u32, String)> {
    Archive::new(archive)
        .entries()
        .unwrap()
        .map(|entry| {
            let mut entry = entry.unwrap();
            let header = entry.header().clone();
            assert_eq!(
                (header.mtime().unwrap(), header.uid().unwrap(), header.gid().unwrap()),
                (1, 0, 0),
            );
            let path = entry
                .path()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let mut contents = String::new();
            entry.read_to_string(&mut contents).unwrap();
            if let Some(target) = entry.link_name().unwrap() {
                contents = target.to_string_lossy().into_owned();
            }
            (path, header.entry_type(), header.mode().unwrap(), contents)
        })
        .collect()
}

fn raw_entries(archive: &[u8]) -> Vec<(String, Vec<u8>)> {
    Archive::new(archive)
        .entries()
        .unwrap()
        .map(|entry| {
            let mut entry = entry.unwrap();
            let mut contents = Vec::new();
            entry.read_to_end(&mut contents).unwrap();
            (
                entry
                    .path()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                contents,
            )
        })
        .collect()
}

/// A store with the tool `tool-1.0`, and beside it an application directory.
fn fixture() -> (TempDir, Store) {
    let temp = TempDir::new().unwrap();
    let store = Store::at(temp.path().join("nix")).unwrap();
    let tool = store.location_of(&path("tool-1.0"));
    fs::create_dir_all(tool.join("bin")).unwrap();
    fs::write(tool.join("bin/tool"), "#!/bin/sh\n").unwrap();
    fs::set_permissions(tool.join("bin/tool"), fs::Permissions::from_mode(0o555)).unwrap();
    fs::write(tool.join("readme"), "read me").unwrap();
    fs::set_permissions(tool.join("readme"), fs::Permissions::from_mode(0o444)).unwrap();
    let app = temp.path().join("app");
    fs::create_dir_all(app.join("node_modules/.pnpm/dep")).unwrap();
    fs::write(app.join("server.js"), "serve()").unwrap();
    fs::set_permissions(app.join("server.js"), fs::Permissions::from_mode(0o644)).unwrap();
    symlink(".pnpm/dep", app.join("node_modules/dep")).unwrap();
    (temp, store)
}

fn image(temp: &Path, store: &Store) -> Image {
    let tool = path("tool-1.0");
    Image {
        layers: vec![
            Layer::StorePaths(vec![tool.clone()]),
            Layer::base(store, &[&tool], None).unwrap(),
            Layer::Copy { source: temp.join("app"), target: "srv/app".into() },
        ],
        config: Config {
            reference: "example:1.0".to_string(),
            architecture: "arm64",
            env: [("PATH".to_string(), "/usr/bin".to_string())].into(),
            command: vec!["tool".to_string(), "--serve".to_string()],
            working_directory: Some("/srv/app".to_string()),
        },
    }
}

#[test]
fn a_name_without_a_tag_gets_latest() {
    assert_eq!(reference("app"), "app:latest");
    assert_eq!(reference("app:1.2"), "app:1.2");
    assert_eq!(reference("localhost:5000/team/app"), "localhost:5000/team/app:latest");
}

#[test]
fn each_store_path_gets_a_layer_with_the_most_referenced_first() {
    let closure = closure(&[
        ("glibc", &["glibc"]),
        ("node", &["node", "openssl", "glibc"]),
        ("openssl", &["glibc"]),
        ("zlib", &["glibc"]),
    ]);
    let expected =
        ["glibc", "openssl", "node", "zlib"].map(|name| Layer::StorePaths(vec![path(name)]));
    assert_eq!(store_layers(&closure), expected);
}

#[test]
fn the_paths_past_the_layer_limit_share_the_last_layer() {
    let names: Vec<String> = (0..MAX_STORE_LAYERS + 5)
        .map(|index| format!("lib{index:03}"))
        .collect();
    let entries: Vec<(&str, &[&str])> = names
        .iter()
        .map(|name| (name.as_str(), [].as_slice()))
        .collect();

    let layers = store_layers(&closure(&entries));

    assert_eq!(layers.len(), MAX_STORE_LAYERS);
    assert_eq!(layers[0], Layer::StorePaths(vec![path("lib000")]));
    let Some(Layer::StorePaths(shared)) = layers.last() else { panic!("{layers:?}") };
    assert_eq!(shared.len(), 6);
    assert_eq!(shared.last(), Some(&path(&names[MAX_STORE_LAYERS + 4])));
}

#[test]
fn a_layer_holds_its_files_with_fixed_ownership_and_time() {
    let (temp, store) = fixture();
    let Image { layers, .. } = image(temp.path(), &store);
    let written: Vec<Vec<(String, EntryType, u32, String)>> = layers
        .iter()
        .map(|layer| {
            let mut archive = Vec::new();
            layer.write(&store, &mut archive).unwrap();
            entries(&archive)
        })
        .collect();
    let entry = |path: &str, kind, mode, contents: &str| {
        (path.to_string(), kind, mode, contents.to_string())
    };
    let (directory, file, link) = (EntryType::Directory, EntryType::Regular, EntryType::Symlink);
    let tool = "nix/store/1q8w6gl1ll0mwfkqc3c2yx005s6wwfrl-tool-1.0";

    assert_eq!(
        written[0],
        [
            entry(tool, directory, 0o755, ""),
            entry(&format!("{tool}/bin"), directory, 0o755, ""),
            entry(&format!("{tool}/bin/tool"), file, 0o555, "#!/bin/sh\n"),
            entry(&format!("{tool}/readme"), file, 0o444, "read me"),
        ],
    );
    assert_eq!(
        written[1],
        [
            entry("etc", directory, 0o755, ""),
            entry("etc/group", file, 0o644, "root:x:0:\nnobody:x:65534:\n"),
            entry(
                "etc/passwd",
                file,
                0o644,
                "root:x:0:0:root:/root:/bin/sh\nnobody:x:65534:65534:nobody:/:/bin/sh\n",
            ),
            entry("root", directory, 0o700, ""),
            entry("tmp", directory, 0o1777, ""),
            entry("usr", directory, 0o755, ""),
            entry("usr/bin", directory, 0o755, ""),
            entry("usr/bin/tool", link, 0o777, &format!("/{tool}/bin/tool")),
            entry("bin", link, 0o777, "usr/bin"),
        ],
    );
    assert_eq!(
        written[2],
        [
            entry("srv/app", directory, 0o755, ""),
            entry("srv/app/node_modules", directory, 0o755, ""),
            entry("srv/app/node_modules/.pnpm", directory, 0o755, ""),
            entry("srv/app/node_modules/.pnpm/dep", directory, 0o755, ""),
            entry("srv/app/node_modules/dep", link, 0o777, ".pnpm/dep"),
            entry("srv/app/server.js", file, 0o644, "serve()"),
        ],
    );
}

#[test]
fn the_first_package_to_hold_a_command_gets_its_link() {
    let (_temp, store) = fixture();
    let other = path("other-2.0");
    fs::create_dir_all(store.location_of(&other).join("bin")).unwrap();
    for name in ["tool", "more"] {
        fs::write(
            store
                .location_of(&other)
                .join("bin")
                .join(name),
            "",
        )
        .unwrap();
    }

    let Layer::Base { commands, .. } =
        Layer::base(&store, &[&path("tool-1.0"), &other, &path("absent")], None).unwrap()
    else {
        panic!("not a base layer")
    };

    let store_directory = "/nix/store/1q8w6gl1ll0mwfkqc3c2yx005s6wwfrl";
    let expected = [
        ("more", format!("{store_directory}-other-2.0/bin/more")),
        ("tool", format!("{store_directory}-tool-1.0/bin/tool")),
    ];
    assert_eq!(
        commands,
        expected
            .map(|(name, target)| (name.into(), target.into()))
            .into(),
    );
}

#[test]
fn writes_an_archive_that_names_each_layer_by_its_digest() {
    let (temp, store) = fixture();
    let image = image(temp.path(), &store);
    let mut archive = Vec::new();

    let size = image.write(&store, &mut archive).unwrap();

    let files = raw_entries(&archive);
    let (layers, documents) = files.split_at(3);
    let digests: Vec<String> = layers
        .iter()
        .map(|(name, contents)| {
            let digest = format!("{:x}", Sha256::digest(contents));
            assert_eq!(name, &format!("{digest}/layer.tar"));
            digest
        })
        .collect();
    assert_eq!(
        size,
        layers
            .iter()
            .map(|(_, contents)| contents.len() as u64)
            .sum::<u64>(),
    );
    for ((_, contents), layer) in layers.iter().zip(&image.layers) {
        let mut expected = Vec::new();
        layer.write(&store, &mut expected).unwrap();
        assert!(contents == &expected, "{layer} is not written as it is measured");
    }

    let [(description_name, description), (index_name, index)] = documents else {
        panic!(
            "{:?}",
            documents
                .iter()
                .map(|(name, _)| name)
                .collect::<Vec<_>>(),
        )
    };
    assert_eq!(description_name, &format!("{:x}.json", Sha256::digest(description)));
    assert_eq!(index_name, "manifest.json");
    assert_eq!(
        serde_json::from_slice::<Value>(index).unwrap(),
        json!([{
            "Config": description_name,
            "RepoTags": ["example:1.0"],
            "Layers": digests.iter().map(|digest| format!("{digest}/layer.tar")).collect::<Vec<_>>(),
        }]),
    );
    let created = "1970-01-01T00:00:01Z";
    let history = [
        "pnpz export: /nix/store/1q8w6gl1ll0mwfkqc3c2yx005s6wwfrl-tool-1.0",
        "pnpz export: commands, users, and /tmp",
        "pnpz export: files at /srv/app",
    ];
    assert_eq!(
        serde_json::from_slice::<Value>(description).unwrap(),
        json!({
            "architecture": "arm64",
            "os": "linux",
            "created": created,
            "config": {
                "Env": ["PATH=/usr/bin"],
                "Cmd": ["tool", "--serve"],
                "WorkingDir": "/srv/app",
            },
            "rootfs": {
                "type": "layers",
                "diff_ids": digests.iter().map(|digest| format!("sha256:{digest}")).collect::<Vec<_>>(),
            },
            "history": history.map(|created_by| json!({ "created": created, "created_by": created_by })),
        }),
    );
}

#[test]
fn writes_the_same_archive_every_time() {
    let (temp, store) = fixture();
    let image = image(temp.path(), &store);
    let written = || {
        let mut archive = Vec::new();
        image.write(&store, &mut archive).unwrap();
        archive
    };
    assert!(written() == written());
}

#[test]
fn follows_a_copied_source_that_is_a_symlink() {
    let (temp, store) = fixture();
    symlink("app/node_modules", temp.path().join("modules")).unwrap();
    let layer = Layer::Copy { source: temp.path().join("modules"), target: "modules".into() };
    let mut archive = Vec::new();

    layer.write(&store, &mut archive).unwrap();

    let written: Vec<(String, EntryType)> = entries(&archive)
        .into_iter()
        .map(|(path, kind, _, _)| (path, kind))
        .collect();
    let expected = [
        ("modules", EntryType::Directory),
        ("modules/.pnpm", EntryType::Directory),
        ("modules/.pnpm/dep", EntryType::Directory),
        ("modules/dep", EntryType::Symlink),
    ];
    assert_eq!(written, expected.map(|(path, kind)| (path.to_string(), kind)));
}

#[test]
fn reports_the_path_it_could_not_add() {
    let (temp, store) = fixture();
    let missing = temp.path().join("missing");
    let layer = Layer::Copy { source: missing.clone(), target: "app".into() };

    let error = layer
        .write(&store, Vec::new())
        .unwrap_err();

    assert!(
        error
            .to_string()
            .starts_with(&format!("{}: ", missing.display())),
        "{error}",
    );
}

/// A store that holds the loader of each of `glibcs`, and store paths named
/// after glibc that hold none.
fn store_with_loaders(glibcs: &[&str]) -> (TempDir, Store, Vec<StorePath>) {
    let (temp, store) = fixture();
    for name in glibcs {
        let directory = store
            .location_of(&path(name))
            .join("lib");
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("ld-linux-x86-64.so.2"), "").unwrap();
    }
    for name in ["glibc-2.50-1-bin", "glibc-locales-2.60"] {
        fs::create_dir_all(
            store
                .location_of(&path(name))
                .join("lib"),
        )
        .unwrap();
    }
    let paths = ["glibc-2.50-1-bin", "glibc-locales-2.60", "tool-1.0"]
        .iter()
        .chain(glibcs)
        .copied()
        .map(path)
        .collect();
    (temp, store, paths)
}

#[test]
fn links_the_loader_of_the_newest_glibc_where_programs_expect_it() {
    let (_temp, store, paths) = store_with_loaders(&["glibc-2.9-66", "glibc-2.44-25"]);

    let link = loader_link(&store, &paths, "x86_64-linux");

    let glibc = "/nix/store/1q8w6gl1ll0mwfkqc3c2yx005s6wwfrl-glibc-2.44-25";
    let expected =
        ("lib64/ld-linux-x86-64.so.2".into(), format!("{glibc}/lib/ld-linux-x86-64.so.2").into());
    assert_eq!(link, Some(expected));
    assert_eq!(loader_link(&store, &paths, "aarch64-linux"), None);
    assert_eq!(loader_link(&store, &paths, "aarch64-darwin"), None);
}

#[test]
fn links_no_loader_when_the_image_holds_no_glibc() {
    let (_temp, store, paths) = store_with_loaders(&[]);
    assert_eq!(loader_link(&store, &paths, "x86_64-linux"), None);
}

#[test]
fn the_base_layer_holds_the_loader_link() {
    let (_temp, store, paths) = store_with_loaders(&["glibc-2.44-25"]);
    let loader = loader_link(&store, &paths, "x86_64-linux");
    let mut archive = Vec::new();
    Layer::base(&store, &[], loader)
        .unwrap()
        .write(&store, &mut archive)
        .unwrap();

    let written = entries(&archive);

    let glibc = "/nix/store/1q8w6gl1ll0mwfkqc3c2yx005s6wwfrl-glibc-2.44-25";
    let expected = [
        ("lib64".to_string(), EntryType::Directory, 0o755, String::new()),
        (
            "lib64/ld-linux-x86-64.so.2".to_string(),
            EntryType::Symlink,
            0o777,
            format!("{glibc}/lib/ld-linux-x86-64.so.2"),
        ),
    ];
    assert_eq!(written[written.len() - 2..], expected);
}
