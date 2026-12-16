use crate::render::{
    self,
    Layout,
};

/// Incremental key-ordering state matching [`render::target_order`] across a
/// sequence of insertions into one mapping.
pub(super) enum KeyOrderState {
    Unordered,
    Alphabetical { existing: Vec<String>, min_key: Option<String> },
    PackagesFirst { existing: Vec<String>, has_packages: bool },
}

impl KeyOrderState {
    pub(super) fn new(existing: Vec<String>) -> Self {
        match render::detect_key_layout(&existing) {
            Layout::Unordered => Self::Unordered,
            Layout::Alphabetical => {
                let min_key = existing.first().cloned();
                Self::Alphabetical { existing, min_key }
            }
            Layout::PackagesFirst => {
                let has_packages = !existing.is_empty();
                Self::PackagesFirst { existing, has_packages }
            }
        }
    }

    pub(super) fn is_unordered(&self) -> bool {
        matches!(self, Self::Unordered)
    }

    /// Slot index in `0..=existing_count` where a newly inserted `key` belongs.
    pub(super) fn slot_for(&mut self, key: &str, existing_count: usize) -> usize {
        match self {
            Self::Unordered => existing_count,
            Self::Alphabetical { .. } => self.slot_alphabetical(key),
            Self::PackagesFirst { .. } => self.slot_packages_first(key),
        }
    }

    fn slot_alphabetical(&mut self, key: &str) -> usize {
        let Self::Alphabetical { existing, min_key } = self else {
            return 0;
        };
        let slot = existing.partition_point(|item| item.as_str() < key);
        if min_key
            .as_ref()
            .is_none_or(|min| key < min.as_str())
        {
            *min_key = Some(key.to_string());
            if key == "packages" {
                let moved = std::mem::take(existing);
                *self = Self::PackagesFirst { existing: moved, has_packages: true };
            }
        }
        slot
    }

    fn slot_packages_first(&mut self, key: &str) -> usize {
        let Self::PackagesFirst { existing, has_packages } = self else {
            return 0;
        };
        if !*has_packages {
            if key == "packages" {
                *has_packages = true;
            } else {
                *self = Self::Alphabetical { existing: Vec::new(), min_key: Some(key.to_string()) };
            }
            return 0;
        }
        let start = usize::from(existing.first().map(String::as_str) == Some("packages"));
        start + existing[start..].partition_point(|item| item.as_str() < key)
    }

    pub(super) fn sort_by_key<'text, Item>(
        &self,
        items: &mut [Item],
        key_of: impl Fn(&Item) -> &'text str,
    ) {
        match self {
            Self::Unordered => {}
            Self::Alphabetical { .. } => {
                items.sort_by(|left, right| key_of(left).cmp(key_of(right)));
            }
            Self::PackagesFirst { .. } => {
                items.sort_by(|left, right| {
                    let left_key = key_of(left);
                    let right_key = key_of(right);
                    (left_key != "packages", left_key).cmp(&(right_key != "packages", right_key))
                });
            }
        }
    }
}
