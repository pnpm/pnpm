use rustc_hash::FxHashMap as HashMap;

/// Compact bitset over interned shadowable alias indices. Up to 128 aliases fit
/// inline with zero heap allocation; larger workspaces spill into heap words.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct AliasMask {
    inline: u128,
    extra: Vec<u64>,
}

impl AliasMask {
    pub(super) fn is_empty(&self) -> bool {
        self.inline == 0 && self.extra.iter().all(|&word| word == 0)
    }

    pub(super) fn set(&mut self, bit: usize) {
        if bit < 128 {
            self.inline |= 1u128 << bit;
            return;
        }
        let word_idx = (bit - 128) / 64;
        let bit_idx = (bit - 128) % 64;
        if self.extra.len() <= word_idx {
            self.extra.resize(word_idx + 1, 0);
        }
        self.extra[word_idx] |= 1u64 << bit_idx;
    }

    pub(super) fn or_assign(&mut self, other: &Self) {
        self.inline |= other.inline;
        if other.extra.is_empty() {
            return;
        }
        if self.extra.len() < other.extra.len() {
            self.extra.resize(other.extra.len(), 0);
        }
        for (dst, &src) in self.extra.iter_mut().zip(&other.extra) {
            *dst |= src;
        }
    }

    pub(super) fn intersects(&self, other: &Self) -> bool {
        if (self.inline & other.inline) != 0 {
            return true;
        }
        self.extra
            .iter()
            .zip(&other.extra)
            .any(|(&a, &b)| (a & b) != 0)
    }

    pub(super) fn has_bits_not_in(&self, allowed: &Self) -> bool {
        if (self.inline & !allowed.inline) != 0 {
            return true;
        }
        self.extra
            .iter()
            .enumerate()
            .any(|(idx, &word)| {
                (word
                    & !allowed.extra
                        .get(idx)
                        .copied()
                        .unwrap_or(0))
                    != 0
            })
    }

    pub(super) fn push_set_bits(&self, other: Option<&Self>, out: &mut Vec<usize>) {
        let mut inline = self.inline | other.map_or(0, |rhs| rhs.inline);
        while inline != 0 {
            let bit = inline.trailing_zeros() as usize;
            out.push(bit);
            inline &= inline - 1;
        }
        let other_extra = other
            .map(|rhs| rhs.extra.as_slice())
            .unwrap_or(&[]);
        push_extra_bits(&self.extra, other_extra, out);
    }
}

fn push_extra_bits(left: &[u64], right: &[u64], out: &mut Vec<usize>) {
    let len = left.len().max(right.len());
    for word_idx in 0..len {
        let mut word = left.get(word_idx).copied().unwrap_or(0)
            | right
                .get(word_idx)
                .copied()
                .unwrap_or(0);
        while word != 0 {
            let bit = word.trailing_zeros() as usize;
            out.push(128 + word_idx * 64 + bit);
            word &= word - 1;
        }
    }
}

#[derive(Default)]
pub(super) struct ShadowableAliasIndex {
    names: Vec<Box<str>>,
    by_name: HashMap<Box<str>, usize>,
}

impl ShadowableAliasIndex {
    pub(super) fn intern(&mut self, name: &str) -> (usize, bool) {
        if let Some(&bit) = self.by_name.get(name) {
            return (bit, false);
        }
        let bit = self.names.len();
        let boxed: Box<str> = name.into();
        self.by_name.insert(boxed.clone(), bit);
        self.names.push(boxed);
        (bit, true)
    }

    pub(super) fn bit_of(&self, name: &str) -> Option<usize> {
        self.by_name.get(name).copied()
    }

    pub(super) fn name(&self, bit: usize) -> &str {
        &self.names[bit]
    }
}
