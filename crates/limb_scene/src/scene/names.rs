//! Which entities have a name. Every change of a `Tag` is entered here at once,
//! so there is nothing to invalidate, and a missing name costs one look.

use std::collections::{BTreeSet, HashMap, hash_map::Entry};

use uuid::Uuid;

#[derive(Default)]
pub(super) struct Names(HashMap<String, Named>);

/// Most names have one entity.
enum Named {
    One(Uuid),
    Many(BTreeSet<Uuid>),
}

impl Names {
    pub(super) fn smallest(&self, name: &str) -> Option<Uuid> {
        match self.0.get(name)? {
            Named::One(uuid) => Some(*uuid),
            Named::Many(uuids) => uuids.first().copied(),
        }
    }

    pub(super) fn only(&self, name: &str) -> Option<Uuid> {
        match self.0.get(name)? {
            Named::One(uuid) => Some(*uuid),
            Named::Many(_) => None,
        }
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn add(&mut self, name: &str, uuid: Uuid) {
        match self.0.entry(name.to_owned()) {
            Entry::Vacant(entry) => {
                entry.insert(Named::One(uuid));
            }
            Entry::Occupied(mut entry) => match entry.get_mut() {
                Named::One(other) => {
                    let both = BTreeSet::from([*other, uuid]);
                    entry.insert(Named::Many(both));
                }
                Named::Many(uuids) => {
                    uuids.insert(uuid);
                }
            },
        }
    }

    pub(super) fn remove(&mut self, name: &str, uuid: Uuid) {
        let named = self
            .0
            .get_mut(name)
            .expect("the name of a live entity is known");
        if let Named::Many(uuids) = named {
            uuids.remove(&uuid);
            if uuids.len() == 1 {
                *named = Named::One(*uuids.first().expect("one entity is left"));
            }
        } else {
            self.0.remove(name);
        }
    }
}
