use super::super::HashMap;

/// Compact bitset over interned shadowable alias indices. Up to 128 aliases fit
/// inline with zero heap allocation; larger workspaces spill into boxed words.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct AliasMask {
    inline: u128,
    extra: Option<Box<[u64]>>,
}

impl AliasMask {
    pub(super) fn is_empty(&self) -> bool {
        self.inline == 0
            && self.extra
                .as_deref()
                .map(|words| words.iter())
                .is_none_or(|mut iter| iter.all(|&word| word == 0))
    }

    pub(super) fn set(&mut self, bit: usize) {
        if bit < 128 {
            self.inline |= 1u128 << bit;
            return;
        }
        let word_idx = (bit - 128) / 64;
        let bit_idx = (bit - 128) % 64;
        let mut words = self.extra
            .take()
            .map(Vec::from)
            .unwrap_or_default();
        if words.len() <= word_idx {
            words.resize(word_idx + 1, 0);
        }
        words[word_idx] |= 1u64 << bit_idx;
        self.extra = Some(words.into_boxed_slice());
    }

    pub(super) fn or_assign(&mut self, other: &Self) {
        self.inline |= other.inline;
        let Some(other_words) = other.extra.as_deref() else {
            return;
        };
        let mut words = self.extra
            .take()
            .map(Vec::from)
            .unwrap_or_default();
        if words.len() < other_words.len() {
            words.resize(other_words.len(), 0);
        }
        for (dst, &src) in words.iter_mut().zip(other_words) {
            *dst |= src;
        }
        self.extra = Some(words.into_boxed_slice());
    }

    pub(super) fn intersects(&self, other: &Self) -> bool {
        if (self.inline & other.inline) != 0 {
            return true;
        }
        let (Some(left), Some(right)) = (self.extra.as_deref(), other.extra.as_deref()) else {
            return false;
        };
        left.iter()
            .zip(right)
            .any(|(&a, &b)| (a & b) != 0)
    }

    pub(super) fn has_bits_not_in(&self, allowed: &Self) -> bool {
        if (self.inline & !allowed.inline) != 0 {
            return true;
        }
        let Some(words) = self.extra.as_deref() else {
            return false;
        };
        let allowed_words = allowed.extra.as_deref().unwrap_or(&[]);
        words
            .iter()
            .enumerate()
            .any(|(idx, &word)| {
                (word
                    & !allowed_words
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
        push_extra_bits(self.extra.as_deref(), other.and_then(|rhs| rhs.extra.as_deref()), out);
    }
}

fn push_extra_bits(left: Option<&[u64]>, right: Option<&[u64]>, out: &mut Vec<usize>) {
    let left_words = left.unwrap_or(&[]);
    let right_words = right.unwrap_or(&[]);
    let len = left_words.len().max(right_words.len());
    for word_idx in 0..len {
        let mut word = left_words
            .get(word_idx)
            .copied()
            .unwrap_or(0)
            | right_words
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
