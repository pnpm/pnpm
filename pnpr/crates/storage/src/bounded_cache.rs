use std::{
    borrow::Borrow,
    collections::{
        HashMap,
        VecDeque,
    },
    hash::Hash,
};

/// A map that drops its oldest entries once their weights exceed a budget.
#[derive(Debug)]
pub struct BoundedCache<Key, Value> {
    entries: HashMap<Key, Entry<Value>>,
    /// Keys in insertion order, with the insertion that put them there.
    order: VecDeque<(Key, u64)>,
    weight: usize,
    insertions: u64,
}

#[derive(Debug)]
struct Entry<Value> {
    value: Value,
    weight: usize,
    insertion: u64,
}

impl<Key, Value> Default for BoundedCache<Key, Value> {
    fn default() -> Self {
        Self { entries: HashMap::new(), order: VecDeque::new(), weight: 0, insertions: 0 }
    }
}

impl<Key: Clone + Eq + Hash, Value> BoundedCache<Key, Value> {
    /// The value stored for `key`.
    pub fn get<Query>(&self, key: &Query) -> Option<&Value>
    where
        Key: Borrow<Query>,
        Query: Eq + Hash + ?Sized,
    {
        self.entries.get(key).map(|entry| &entry.value)
    }

    /// Remove and return the value stored for `key`.
    pub fn remove<Query>(&mut self, key: &Query) -> Option<Value>
    where
        Key: Borrow<Query>,
        Query: Eq + Hash + ?Sized,
    {
        let removed = self.entries.remove(key)?;
        self.weight -= removed.weight;
        Some(removed.value)
    }

    /// Number of entries currently retained.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the cache retains no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Insert an entry no heavier than `budget`, evicting oldest entries to fit.
    ///
    /// Returns the values the insert replaced or evicted, so a caller holding
    /// a lock around the cache can drop them after releasing it.
    pub fn insert(&mut self, key: Key, value: Value, weight: usize, budget: usize) -> Vec<Value> {
        let mut displaced = Vec::new();
        if weight > budget {
            return displaced;
        }
        self.insertions += 1;
        let entry = Entry { value, weight, insertion: self.insertions };
        if let Some(replaced) = self.entries.insert(key.clone(), entry) {
            self.weight -= replaced.weight;
            displaced.push(replaced.value);
        }
        self.weight += weight;
        self.order.push_back((key, self.insertions));
        while self.weight > budget {
            let Some((oldest, insertion)) = self.order.pop_front() else { break };
            if self.entries
                .get(&oldest)
                .is_some_and(|entry| entry.insertion == insertion)
                && let Some(evicted) = self.entries.remove(&oldest)
            {
                self.weight -= evicted.weight;
                displaced.push(evicted.value);
            }
        }
        // A replaced entry leaves its old position behind; drop those before
        // they outnumber the live ones.
        if self.order.len() > 2 * self.entries.len() + 64 {
            let entries = &self.entries;
            self.order.retain(|(key, insertion)| {
                entries
                    .get(key)
                    .is_some_and(|entry| entry.insertion == *insertion)
            });
        }
        displaced
    }
}

#[cfg(test)]
#[path = "bounded_cache_tests.rs"]
mod tests;
