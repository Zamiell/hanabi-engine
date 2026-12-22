//! Bounded memoization containers. Reaching a bound drops cached values only,
//! so every user must cache pure functions of the key.

use std::{
    collections::{HashMap, VecDeque},
    hash::Hash,
};

/// Keeps the newest `limit` entries in insertion order and evicts the oldest
/// first. Lookups scan linearly: the keys these caches compare (whole views)
/// are not hashable cheaply, and the bounds are small.
pub(crate) struct BoundedFifo<T> {
    entries: VecDeque<T>,
    limit: usize,
}

impl<T> BoundedFifo<T> {
    pub(crate) const fn new(limit: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            limit,
        }
    }

    /// Entries from oldest to newest.
    pub(crate) fn iter(&self) -> impl Iterator<Item = &T> {
        self.entries.iter()
    }

    /// The oldest entry matching `predicate`.
    pub(crate) fn find(&self, predicate: impl FnMut(&&T) -> bool) -> Option<&T> {
        self.entries.iter().find(predicate)
    }

    pub(crate) fn push(&mut self, entry: T) {
        if self.entries.len() == self.limit {
            self.entries.pop_front();
        }
        self.entries.push_back(entry);
    }

    #[cfg(test)]
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }
}

/// Two hashed generations that together hold at most `limit` entries (each
/// generation holds `limit / 2`). A hit in the older generation is promoted;
/// inserting a new key into a full current generation retires the older one
/// and starts a new current one, so the recently used working set survives a
/// rotation. A limit of one keeps a single entry.
pub(crate) struct TwoGenerationCache<K, V> {
    current: HashMap<K, V>,
    previous: HashMap<K, V>,
    limit: usize,
}

impl<K: Eq + Hash, V: Clone> TwoGenerationCache<K, V> {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            current: HashMap::new(),
            previous: HashMap::new(),
            limit,
        }
    }

    pub(crate) fn get(&mut self, key: &K) -> Option<V> {
        if let Some(value) = self.current.get(key) {
            return Some(value.clone());
        }
        let (key, value) = self.previous.remove_entry(key)?;
        let result = value.clone();
        self.insert(key, value);
        Some(result)
    }

    /// Inserts `value`, returning the number of entries retired by a
    /// rotation (`None` when the generations did not rotate).
    pub(crate) fn insert(&mut self, key: K, value: V) -> Option<usize> {
        self.previous.remove(&key);
        let generation_limit = (self.limit / 2).max(1);
        let mut retired = None;
        if self.current.len() >= generation_limit && !self.current.contains_key(&key) {
            retired = Some(self.previous.len());
            self.previous.clear();
            if self.limit > 1 {
                std::mem::swap(&mut self.current, &mut self.previous);
            } else {
                self.current.clear();
            }
        }
        self.current.insert(key, value);
        retired
    }
}

#[cfg(test)]
impl<K: Eq + Hash, V> TwoGenerationCache<K, V> {
    /// Entries in both generations.
    pub(crate) fn len(&self) -> usize {
        self.current.len() + self.previous.len()
    }

    /// Inserts without rotating: the caller manages the bound.
    pub(crate) fn insert_unbounded(&mut self, key: K, value: V) {
        self.current.insert(key, value);
    }

    pub(crate) fn clear(&mut self) {
        self.current.clear();
        self.previous.clear();
    }

    pub(crate) const fn limit(&self) -> usize {
        self.limit
    }

    pub(crate) fn previous_len(&self) -> usize {
        self.previous.len()
    }

    pub(crate) fn in_current(&self, key: &K) -> bool {
        self.current.contains_key(key)
    }

    pub(crate) fn in_previous(&self, key: &K) -> bool {
        self.previous.contains_key(key)
    }
}

#[cfg(test)]
mod tests {
    use super::{BoundedFifo, TwoGenerationCache};

    #[test]
    fn bounded_fifo_evicts_the_oldest_entry() {
        let mut cache = BoundedFifo::new(2);
        cache.push(1);
        cache.push(2);
        cache.push(3);
        assert_eq!(cache.iter().copied().collect::<Vec<_>>(), [2, 3]);
        assert_eq!(cache.find(|entry| **entry > 1), Some(&2));
    }

    #[test]
    fn two_generation_cache_promotes_previous_hits() {
        let mut cache = TwoGenerationCache::new(4);
        assert_eq!(cache.insert(1, 'a'), None);
        assert_eq!(cache.insert(2, 'b'), None);
        assert_eq!(cache.insert(3, 'c'), Some(0));
        assert_eq!(cache.len(), 3);
        // 1 is promoted from the previous generation into the current one.
        assert_eq!(cache.get(&1), Some('a'));
        // The current generation {3, 1} is full; 4 retires {2}.
        assert_eq!(cache.insert(4, 'd'), Some(1));
        assert_eq!(cache.get(&2), None);
        assert_eq!(cache.get(&3), Some('c'));
        assert_eq!(cache.get(&1), Some('a'));
    }
}
