use std::{
    collections::{
        HashMap,
        HashSet,
        hash_map::{
            DefaultHasher,
            Entry,
        },
    },
    hash::{
        Hash,
        Hasher,
    },
};

use pnpm_lockfile::{
    BinaryArchive,
    BinaryResolution,
    BinarySpec,
    LockfileResolution,
    PackageKey,
    PkgName,
    TarballRevision,
    VariationsResolution,
    VersionPart,
};

#[derive(Clone, Copy)]
struct SeenEntry<'a> {
    build: &'a [node_semver::Identifier],
    resolution: &'a LockfileResolution,
}

impl PartialEq for SeenEntry<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.build == other.build && self.resolution == other.resolution
    }
}

impl Eq for SeenEntry<'_> {}

impl Hash for SeenEntry<'_> {
    fn hash<HashState: Hasher>(&self, state: &mut HashState) {
        self.build.hash(state);
        hash_resolution(self.resolution, state);
    }
}

enum SeenResolutions<'a> {
    One(SeenEntry<'a>),
    Many(HashSet<SeenEntry<'a>>),
}

pub(super) struct ResolutionDeduper<'a> {
    seen: HashMap<(&'a PkgName, &'a VersionPart), SeenResolutions<'a>>,
}

impl<'a> ResolutionDeduper<'a> {
    pub(super) fn with_capacity(capacity: usize) -> Self {
        Self { seen: HashMap::with_capacity(capacity) }
    }

    pub(super) fn insert(
        &mut self,
        key: &'a PackageKey,
        resolution: &'a LockfileResolution,
    ) -> bool {
        let candidate = SeenEntry { build: semver_build(key.suffix.version()), resolution };
        let slot = match self.seen.entry((&key.name, key.suffix.version())) {
            Entry::Vacant(slot) => {
                slot.insert(SeenResolutions::One(candidate));
                return true;
            }
            Entry::Occupied(slot) => slot.into_mut(),
        };
        match slot {
            SeenResolutions::One(existing) if *existing == candidate => false,
            SeenResolutions::One(existing) => {
                *slot = SeenResolutions::Many(HashSet::from([*existing, candidate]));
                true
            }
            SeenResolutions::Many(set) => set.insert(candidate),
        }
    }
}

fn semver_build(version: &VersionPart) -> &[node_semver::Identifier] {
    match version {
        VersionPart::Semver(version) | VersionPart::RegistryQualified { version, .. } => {
            &version.build
        }
        VersionPart::File(_) | VersionPart::NonSemver(_) => &[],
    }
}

fn hash_resolution<HashState: Hasher>(resolution: &LockfileResolution, state: &mut HashState) {
    match resolution {
        LockfileResolution::Tarball(tarball) => {
            0u8.hash(state);
            tarball.tarball.hash(state);
            tarball.integrity.hash(state);
            tarball.revision.map(TarballRevision::get).hash(state);
            tarball.git_hosted.hash(state);
            tarball.path.hash(state);
        }
        LockfileResolution::Registry(registry) => {
            1u8.hash(state);
            registry.integrity.hash(state);
            registry.revision.map(TarballRevision::get).hash(state);
        }
        LockfileResolution::Directory(dir) => {
            2u8.hash(state);
            dir.directory.hash(state);
        }
        LockfileResolution::Git(git) => {
            3u8.hash(state);
            git.repo.hash(state);
            git.commit.hash(state);
            git.integrity.hash(state);
            git.path.hash(state);
        }
        LockfileResolution::Binary(binary) => hash_binary_resolution(binary, state),
        LockfileResolution::Variations(variations) => hash_variations_resolution(variations, state),
        LockfileResolution::Crate(krate) => {
            6u8.hash(state);
            krate.integrity.hash(state);
        }
        LockfileResolution::Pypi(pypi) => (8u8, pypi).hash(state),
        LockfileResolution::Custom(custom) => {
            7u8.hash(state);
            custom.resolution_type.as_str().hash(state);
            hash_json_map(&custom.extra, state);
        }
    }
}

fn hash_binary_resolution<HashState: Hasher>(binary: &BinaryResolution, state: &mut HashState) {
    4u8.hash(state);
    binary.url.hash(state);
    binary.integrity.hash(state);
    match &binary.bin {
        BinarySpec::Single(path) => {
            0u8.hash(state);
            path.hash(state);
        }
        BinarySpec::Map(entries) => {
            1u8.hash(state);
            entries.hash(state);
        }
    }
    let archive_tag: u8 = match binary.archive {
        BinaryArchive::Tarball => 0,
        BinaryArchive::Zip => 1,
        BinaryArchive::File => 2,
        BinaryArchive::Gz => 3,
        BinaryArchive::TarXz => 4,
        BinaryArchive::TarZst => 5,
    };
    archive_tag.hash(state);
    binary.prefix.hash(state);
}

fn hash_variations_resolution<HashState: Hasher>(
    variations: &VariationsResolution,
    state: &mut HashState,
) {
    5u8.hash(state);
    variations.variants.len().hash(state);
    for variant in &variations.variants {
        hash_resolution(&variant.resolution, state);
        variant.targets.len().hash(state);
        for target in &variant.targets {
            target.os.hash(state);
            target.cpu.hash(state);
            target.libc.hash(state);
        }
    }
}

fn hash_json_map<HashState: Hasher>(
    map: &serde_json::Map<String, serde_json::Value>,
    state: &mut HashState,
) {
    map.len().hash(state);
    // `serde_json::Map::eq` ignores insertion order, so combine per-entry hashes commutatively.
    let mut combined = 0u64;
    for (key, value) in map {
        let mut entry_hasher = DefaultHasher::new();
        key.hash(&mut entry_hasher);
        hash_json_value(value, &mut entry_hasher);
        combined ^= entry_hasher.finish();
    }
    combined.hash(state);
}

fn hash_json_value<HashState: Hasher>(value: &serde_json::Value, state: &mut HashState) {
    match value {
        serde_json::Value::Null => 0u8.hash(state),
        serde_json::Value::Bool(flag) => {
            1u8.hash(state);
            flag.hash(state);
        }
        serde_json::Value::Number(num) => {
            2u8.hash(state);
            num.hash(state);
        }
        serde_json::Value::String(text) => {
            3u8.hash(state);
            text.hash(state);
        }
        serde_json::Value::Array(items) => {
            4u8.hash(state);
            items.len().hash(state);
            for item in items {
                hash_json_value(item, state);
            }
        }
        serde_json::Value::Object(map) => {
            5u8.hash(state);
            hash_json_map(map, state);
        }
    }
}
