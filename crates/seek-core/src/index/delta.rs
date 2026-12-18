//! In-memory overlay of changes on top of an immutable segment.

use super::Meta;
use std::collections::HashMap;

/// A base entry whose parent and/or name changed (rename or move).
#[derive(Debug, Clone)]
pub struct Over {
    pub parent: u32,
    pub name: Box<str>,
    pub folded: Box<[u8]>,
}

/// An entry created after the segment was built. Its id is
/// `base_len + index`.
#[derive(Debug, Clone)]
pub struct Added {
    pub parent: u32,
    pub name: Box<str>,
    pub folded: Box<[u8]>,
    pub meta: Meta,
    pub dead: bool,
}

/// Simple growable bitset.
#[derive(Debug, Default, Clone)]
pub struct Bits(Vec<u64>);

impl Bits {
    /// A bitset with `n` cleared bits.
    pub fn new(n: usize) -> Self {
        Bits(vec![0; n.div_ceil(64)])
    }

    /// Reads bit `i` (out of range reads as false).
    #[inline]
    pub fn get(&self, i: u32) -> bool {
        self.0.get(i as usize / 64).is_some_and(|w| w & (1 << (i % 64)) != 0)
    }

    /// Sets bit `i` (ignored when out of range).
    #[inline]
    pub fn set(&mut self, i: u32) {
        if let Some(w) = self.0.get_mut(i as usize / 64) {
            *w |= 1 << (i % 64);
        }
    }

    /// True if no bit is set.
    pub fn none(&self) -> bool {
        self.0.iter().all(|&w| w == 0)
    }
}

/// Changes relative to a segment of `base_len` entries.
#[derive(Debug, Default, Clone)]
pub struct Delta {
    pub base_len: u32,
    /// Base entries that no longer exist.
    pub dead: Bits,
    pub dead_count: u32,
    /// Base entries with a new parent/name.
    pub over: HashMap<u32, Over>,
    pub over_bits: Bits,
    /// New metadata for base entries.
    pub meta: HashMap<u32, Meta>,
    /// Entries created since the segment was built.
    pub added: Vec<Added>,
    pub added_dead: u32,
    /// Children that are not found through the segment's child ranges
    /// (added entries, and relocated base entries), by effective parent.
    pub extra: HashMap<u32, Vec<u32>>,
    /// Number of operations applied.
    pub ops: u64,
}

impl Delta {
    /// An empty delta for a segment of `base_len` entries.
    pub fn new(base_len: u32) -> Self {
        Delta { base_len, dead: Bits::new(base_len as usize), over_bits: Bits::new(base_len as usize), ..Default::default() }
    }

    /// True if nothing changed.
    pub fn is_clean(&self) -> bool {
        self.ops == 0
    }

    /// Rough number of changed records, used to decide when to compact.
    pub fn weight(&self) -> usize {
        self.dead_count as usize + self.over.len() + self.meta.len() + self.added.len()
    }

    /// Removes `id` from `extra[parent]`.
    pub(crate) fn unlink_extra(&mut self, parent: u32, id: u32) {
        if let Some(v) = self.extra.get_mut(&parent) {
            v.retain(|&x| x != id);
            if v.is_empty() {
                self.extra.remove(&parent);
            }
        }
    }

    /// Adds `id` to `extra[parent]`.
    pub(crate) fn link_extra(&mut self, parent: u32, id: u32) {
        let v = self.extra.entry(parent).or_default();
        if !v.contains(&id) {
            v.push(id);
        }
    }
}
