use node_semver::{
    Range,
    Version,
};
use pipe_trait::Pipe;
use pnpm_registry::{
    PackageVersions,
    VersionIndex,
};
use std::{
    collections::HashMap,
    hash::{
        BuildHasher,
        Hasher,
        RandomState,
    },
    mem,
    ops::BitXor,
    sync::{
        Arc,
        LazyLock,
        PoisonError,
        RwLock,
        RwLockReadGuard,
        RwLockWriteGuard,
        atomic::{
            AtomicBool,
            Ordering,
        },
    },
};

pub(super) const SHARD_COUNT: usize = 64;
pub(super) const SHARD_CAPACITY: usize = 128;
pub(super) const MAX_CACHED_RANGE_LEN: usize = 512;

/// Process-global bounded cache of parsed [`Range`]s keyed by their source
/// string. Most installs hit the same handful of ranges thousands of times
/// (the `*` from a CLI add, the `^X` from manifest entries, the few
/// dist-tag fall-backs in `preferred_version_selectors`), and reparsing
/// each is the picker's hottest cost. The cache stores `Option<Arc<Range>>`
/// so the parse error case ("range is unparsable") is memoized too,
/// pickers fall through to the next candidate without retrying the
/// parse.
///
/// Sharded [`RwLock`]s with Clock eviction keep read hits shared across
/// threads while bounding total entries in long-lived hosts.
pub(super) static RANGE_CACHE: LazyLock<RangeCache> = LazyLock::new(RangeCache::new);

#[derive(Clone, Copy)]
struct ShardHashBuilder(u64);

impl BuildHasher for ShardHashBuilder {
    type Hasher = ShardHasher;

    fn build_hasher(&self) -> Self::Hasher {
        ShardHasher(self.0)
    }
}

struct ShardHasher(u64);

impl Hasher for ShardHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        const MULTIPLIER: u64 = 0x517c_c1b7_2722_0a95;
        let mut hash = self.0;
        let (chunks, remainder) = bytes.as_chunks::<8>();
        for chunk in chunks {
            let word = u64::from_ne_bytes(*chunk);
            hash = hash
                .rotate_left(5)
                .bitxor(word)
                .wrapping_mul(MULTIPLIER);
        }
        for &byte in remainder {
            hash = hash
                .rotate_left(5)
                .bitxor(u64::from(byte))
                .wrapping_mul(MULTIPLIER);
        }
        self.0 = hash;
    }
}

#[repr(align(64))]
struct CacheShardLock(RwLock<RangeShard>);

impl CacheShardLock {
    fn with_seed(seed: u64) -> Self {
        Self(RwLock::new(RangeShard::with_seed(seed)))
    }
}

struct CacheSlot {
    key: Arc<str>,
    parsed: Option<Arc<Range>>,
    referenced: AtomicBool,
}

struct RangeShard {
    index: HashMap<Arc<str>, usize, ShardHashBuilder>,
    slots: Vec<CacheSlot>,
    hand: usize,
}

enum CacheLookup {
    Hit(Option<Arc<Range>>),
    Miss,
}

impl RangeShard {
    fn with_seed(seed: u64) -> Self {
        Self { index: HashMap::with_hasher(ShardHashBuilder(seed)), slots: Vec::new(), hand: 0 }
    }

    fn get(&self, range: &str) -> CacheLookup {
        let Some(&slot_index) = self.index.get(range) else {
            return CacheLookup::Miss;
        };
        let slot = &self.slots[slot_index];
        if !slot.referenced.load(Ordering::Relaxed) {
            slot.referenced.store(true, Ordering::Relaxed);
        }
        CacheLookup::Hit(slot.parsed.as_ref().map(Arc::clone))
    }

    fn insert(
        &mut self,
        range: &str,
        parsed: Option<Arc<Range>>,
        shard_capacity: usize,
    ) -> Option<Arc<Range>> {
        if let Some(&slot_index) = self.index.get(range) {
            let slot = &mut self.slots[slot_index];
            *slot.referenced.get_mut() = true;
            return slot.parsed.as_ref().map(Arc::clone);
        }
        if self.slots.len() < shard_capacity {
            let key: Arc<str> = Arc::from(range);
            let slot_index = self.slots.len();
            self.index.insert(Arc::clone(&key), slot_index);
            self.slots.push(CacheSlot {
                key,
                parsed: parsed.as_ref().map(Arc::clone),
                referenced: AtomicBool::new(false),
            });
            return parsed;
        }
        let evict_index = self.next_eviction_slot();
        let key: Arc<str> = Arc::from(range);
        let old_key = mem::replace(&mut self.slots[evict_index].key, Arc::clone(&key));
        self.index.remove(&old_key);
        self.index.insert(key, evict_index);
        self.slots[evict_index].parsed = parsed.as_ref().map(Arc::clone);
        *self.slots[evict_index].referenced.get_mut() = false;
        parsed
    }

    fn next_eviction_slot(&mut self) -> usize {
        loop {
            let current = self.hand;
            self.hand = (current + 1) % self.slots.len();
            if !mem::replace(self.slots[current].referenced.get_mut(), false) {
                return current;
            }
        }
    }
}

pub(super) struct RangeCache {
    hash_builder: RandomState,
    shards: Box<[CacheShardLock]>,
    shard_capacity: usize,
}

impl RangeCache {
    pub(super) fn new() -> Self {
        Self::with_shard_capacity(SHARD_CAPACITY)
    }

    pub(super) fn with_shard_capacity(shard_capacity: usize) -> Self {
        assert!(shard_capacity > 0, "range cache shard capacity must be non-zero");
        let hash_builder = RandomState::new();
        let shard_seed = hash_builder.hash_one(0_u64);
        let shards = (0..SHARD_COUNT).map(|_| CacheShardLock::with_seed(shard_seed)).collect();
        Self { hash_builder, shards, shard_capacity }
    }

    pub(super) fn get_or_parse(&self, range: &str) -> Option<Arc<Range>> {
        if range.len() > MAX_CACHED_RANGE_LEN {
            return parse_range(range);
        }
        let shard_index = self.shard_index(range);
        let lookup = self.read_shard(shard_index).get(range);
        if let CacheLookup::Hit(cached) = lookup {
            return cached;
        }
        let parsed = parse_range(range);
        self.write_shard(shard_index).insert(range, parsed, self.shard_capacity)
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.shards
            .iter()
            .map(|shard| {
                shard.0
                    .read()
                    .unwrap_or_else(PoisonError::into_inner)
                    .slots
                    .len()
            })
            .sum()
    }

    #[cfg(test)]
    pub(super) fn contains_key(&self, range: &str) -> bool {
        let shard_index = self.shard_index(range);
        self.read_shard(shard_index).index.contains_key(range)
    }

    fn shard_index(&self, range: &str) -> usize {
        let masked = self.hash_builder.hash_one(range) & ((SHARD_COUNT as u64) - 1);
        usize::try_from(masked).unwrap_or(0)
    }

    fn read_shard(&self, shard_index: usize) -> RwLockReadGuard<'_, RangeShard> {
        self.shards[shard_index].0.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write_shard(&self, shard_index: usize) -> RwLockWriteGuard<'_, RangeShard> {
        self.shards[shard_index].0.write().unwrap_or_else(PoisonError::into_inner)
    }
}

fn parse_range(range: &str) -> Option<Arc<Range>> {
    let normalized = normalize_partial_lte_comparators(range);
    Range::parse(&normalized).ok().map(Arc::new)
}

pub(super) fn cached_range(range: &str) -> Option<Arc<Range>> {
    RANGE_CACHE.get_or_parse(range)
}

pub(super) fn normalize_partial_lte_comparators(range: &str) -> String {
    let tokens: Vec<&str> = range.split_whitespace().collect();
    let mut normalized = Vec::with_capacity(tokens.len());
    let mut cursor = 0;
    while cursor < tokens.len() {
        let token = tokens[cursor];
        if token == "<="
            && let Some(version) = tokens.get(cursor + 1)
            && let Some(comparator) = partial_lte_upper_bound(version)
        {
            normalized.push(comparator);
            cursor += 2;
            continue;
        }
        if let Some(version) = token.strip_prefix("<=")
            && let Some(comparator) = partial_lte_upper_bound(version)
        {
            normalized.push(comparator);
            cursor += 1;
            continue;
        }
        normalized.push(token.to_string());
        cursor += 1;
    }
    normalized.join(" ")
}

pub(super) fn partial_lte_upper_bound(version: &str) -> Option<String> {
    if version.contains('-') || version.contains('+') || version.contains('*') {
        return None;
    }
    let parts: Vec<&str> = version.split('.').collect();
    match parts.as_slice() {
        [major] if is_digits(major) => {
            let major: u64 = major.parse().ok()?;
            let next_major = major.checked_add(1)?;
            Some(format!("<{next_major}.0.0-0"))
        }
        [major, minor] if is_digits(major) && is_digits(minor) => {
            let minor: u64 = minor.parse().ok()?;
            let next_minor = minor.checked_add(1)?;
            Some(format!("<{major}.{next_minor}.0-0"))
        }
        _ => None,
    }
}

pub(super) fn is_digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

/// Check whether `version` satisfies `range` under node-semver's
/// loose grammar, reusing a cached [`Range`] parse when possible.
/// A parse failure on either input is treated as "doesn't satisfy"
/// so the picker can fall through to the next candidate instead of
/// crashing.
pub(crate) fn semver_satisfies_loose(version: &str, range: &str) -> bool {
    let Ok(parsed_version) = Version::parse(version) else { return false };
    let Some(parsed_range) = cached_range(range) else { return false };
    parsed_version.satisfies(&parsed_range)
}

/// Every version of `versions` that satisfies `range` under node-semver's
/// loose grammar, from the highest to the lowest. Nothing when the range
/// does not parse. Each version is parsed once per packument rather than
/// once per check, as [`semver_satisfies_loose`] parses it.
pub(crate) fn satisfying_versions<'versions>(
    versions: &'versions PackageVersions,
    range: &str,
) -> impl Iterator<Item = VersionIndex> + 'versions {
    range
        .pipe(cached_range)
        .into_iter()
        .flat_map(move |range| {
            versions
                .semver_order()
                .descending()
                .filter(move |(_, version)| version.satisfies(&range))
                .map(|(index, _)| index)
        })
}

/// The highest version of `versions` that satisfies `range`, or among
/// equal versions the lexically first. `None` when none does or the range
/// does not parse.
pub(super) fn max_satisfying(versions: &PackageVersions, range: &str) -> Option<VersionIndex> {
    let range = cached_range(range)?;
    versions
        .semver_order()
        .highest(|_, version| version.satisfies(&range))
}

/// The lowest version of `versions` that satisfies `range`, or among
/// equal versions the lexically first. `None` when none does or the range
/// does not parse.
pub(super) fn min_satisfying(versions: &PackageVersions, range: &str) -> Option<VersionIndex> {
    let range = cached_range(range)?;
    versions
        .semver_order()
        .lowest(|_, version| version.satisfies(&range))
}

/// The lowest version of `versions`, without a range check, or among
/// equal versions the lexically first.
pub(super) fn min_version(versions: &PackageVersions) -> Option<VersionIndex> {
    versions.semver_order().lowest(|_, _| true)
}

#[cfg(test)]
mod tests;
