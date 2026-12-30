//! Values that are worked out again only when what they depend on changes.

use std::sync::Arc;

pub struct Cached<K, V> {
    last: Option<(K, Arc<V>)>,
}

impl<K, V> Default for Cached<K, V> {
    fn default() -> Self {
        Self { last: None }
    }
}

impl<K: PartialEq, V> Cached<K, V> {
    pub fn get(&mut self, key: K, make: impl FnOnce() -> V) -> Arc<V> {
        match &self.last {
            Some((last, value)) if *last == key => value.clone(),
            _ => {
                let value = Arc::new(make());
                self.last = Some((key, value.clone()));
                value
            }
        }
    }
}
