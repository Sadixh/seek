//! Launch history: frequency/recency ("frecency"), query-specific learning,
//! and pinned results.
//!
//! All structures are bounded. Boosts are capped so that history can reorder
//! similar matches but never lift a weak textual match above a clearly
//! better one (see `docs/ARCHITECTURE.md` §6).

use std::collections::HashMap;

const MAX_ITEMS: usize = 2000;
const MAX_QUERIES: usize = 2000;
const MAX_PER_QUERY: usize = 8;
const MAX_PREFIX: usize = 24;
const MAX_PINS: usize = 50;
/// Cap for the frequency boost.
pub const MAX_USAGE_BOOST: i32 = 150;
/// Cap for the query-learning boost.
pub const MAX_LEARN_BOOST: i32 = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stat {
    count: u32,
    last: i64,
}

/// A pinned result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pin {
    pub key: String,
    pub title: String,
}

/// History store.
#[derive(Debug, Default)]
pub struct Usage {
    items: HashMap<String, Stat>,
    queries: HashMap<String, Vec<(String, Stat)>>,
    pins: Vec<Pin>,
    dirty: bool,
    pins_dirty: bool,
}

fn clean(s: &str) -> String {
    s.chars().map(|c| if c == '\t' || c == '\n' || c == '\r' { ' ' } else { c }).take(1024).collect()
}

fn decay(last: i64, now: i64) -> i32 {
    let days = (now - last).max(0) / 86400;
    match days {
        0..=6 => 4,
        7..=29 => 3,
        30..=89 => 2,
        _ => 1,
    }
}

fn log2_boost(count: u32, per: i32) -> i32 {
    (32 - count.leading_zeros()) as i32 * per
}

impl Usage {
    /// Records that `key` was opened after typing `query` (folded).
    pub fn record(&mut self, key: &str, query_folded: &str, now: i64) {
        if key.is_empty() || key.len() > 4096 {
            return;
        }
        let e = self.items.entry(key.to_string()).or_insert(Stat { count: 0, last: now });
        e.count = e.count.saturating_add(1);
        e.last = now;
        let q = query_folded.trim();
        if !q.is_empty() {
            // Learn every prefix (up to MAX_PREFIX chars) so partial typing benefits.
            let mut end_points: Vec<usize> = q.char_indices().map(|(i, _)| i).skip(1).collect();
            end_points.push(q.len());
            for &end in end_points.iter().take(MAX_PREFIX) {
                let p = &q[..end];
                let list = self.queries.entry(p.to_string()).or_default();
                if let Some(x) = list.iter_mut().find(|(k, _)| k == key) {
                    x.1.count = x.1.count.saturating_add(1);
                    x.1.last = now;
                } else {
                    list.push((key.to_string(), Stat { count: 1, last: now }));
                }
                list.sort_by(|a, b| b.1.last.cmp(&a.1.last).then(b.1.count.cmp(&a.1.count)));
                list.truncate(MAX_PER_QUERY);
            }
        }
        self.dirty = true;
        self.evict();
    }

    fn evict(&mut self) {
        if self.items.len() > MAX_ITEMS {
            let mut v: Vec<(String, i64)> = self.items.iter().map(|(k, s)| (k.clone(), s.last)).collect();
            v.sort_by_key(|(_, l)| *l);
            for (k, _) in v.into_iter().take(self.items.len() - MAX_ITEMS) {
                self.items.remove(&k);
            }
        }
        if self.queries.len() > MAX_QUERIES {
            let mut v: Vec<(String, i64)> = self.queries.iter().map(|(k, l)| (k.clone(), l.iter().map(|(_, s)| s.last).max().unwrap_or(0))).collect();
            v.sort_by_key(|(_, l)| *l);
            for (k, _) in v.into_iter().take(self.queries.len() - MAX_QUERIES) {
                self.queries.remove(&k);
            }
        }
    }

    /// Frequency/recency boost for `key` (0..=MAX_USAGE_BOOST).
    pub fn boost(&self, key: &str, now: i64) -> i32 {
        match self.items.get(key) {
            Some(s) => log2_boost(s.count, 25).min(MAX_USAGE_BOOST) * decay(s.last, now) / 4,
            None => 0,
        }
    }

    /// Boost for results previously chosen for this exact query (0..=MAX_LEARN_BOOST).
    pub fn learned(&self, query_folded: &str, key: &str, now: i64) -> i32 {
        let Some(list) = self.queries.get(query_folded.trim()) else { return 0 };
        match list.iter().find(|(k, _)| k == key) {
            Some((_, s)) => (60 + log2_boost(s.count, 20)).min(MAX_LEARN_BOOST) * decay(s.last, now) / 4,
            None => 0,
        }
    }

    /// Keys of recently used results, most recent first.
    pub fn recent(&self, n: usize) -> Vec<String> {
        let mut v: Vec<(&String, &Stat)> = self.items.iter().collect();
        v.sort_by(|a, b| b.1.last.cmp(&a.1.last).then_with(|| a.0.cmp(b.0)));
        v.into_iter().take(n).map(|(k, _)| k.clone()).collect()
    }

    /// Forgets one result everywhere.
    pub fn forget(&mut self, key: &str) {
        self.items.remove(key);
        for l in self.queries.values_mut() {
            l.retain(|(k, _)| k != key);
        }
        self.queries.retain(|_, l| !l.is_empty());
        self.dirty = true;
    }

    /// Clears all history (pins are kept).
    pub fn clear_history(&mut self) {
        self.items.clear();
        self.queries.clear();
        self.dirty = true;
    }

    /// Pins a result. Returns false if already pinned or the list is full.
    pub fn pin(&mut self, key: &str, title: &str) -> bool {
        if self.is_pinned(key) || self.pins.len() >= MAX_PINS || key.is_empty() {
            return false;
        }
        self.pins.push(Pin { key: clean(key), title: clean(title) });
        self.pins_dirty = true;
        true
    }

    /// Removes a pin.
    pub fn unpin(&mut self, key: &str) {
        self.pins.retain(|p| p.key != key);
        self.pins_dirty = true;
    }

    /// True if `key` is pinned.
    pub fn is_pinned(&self, key: &str) -> bool {
        self.pins.iter().any(|p| p.key == key)
    }

    /// All pins in order.
    pub fn pins(&self) -> &[Pin] {
        &self.pins
    }

    /// Number of distinct results in history.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// True if history is empty.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// True if history changed since the last save.
    pub fn take_dirty(&mut self) -> (bool, bool) {
        let r = (self.dirty, self.pins_dirty);
        self.dirty = false;
        self.pins_dirty = false;
        r
    }

    /// Serialises history (not pins).
    pub fn serialize_history(&self) -> String {
        let mut o = String::from("seek-usage\t1\n");
        let mut items: Vec<_> = self.items.iter().collect();
        items.sort_by(|a, b| a.0.cmp(b.0));
        for (k, s) in items {
            o.push_str(&format!("i\t{}\t{}\t{}\n", clean(k), s.count, s.last));
        }
        let mut qs: Vec<_> = self.queries.iter().collect();
        qs.sort_by(|a, b| a.0.cmp(b.0));
        for (q, l) in qs {
            for (k, s) in l {
                o.push_str(&format!("q\t{}\t{}\t{}\t{}\n", clean(q), clean(k), s.count, s.last));
            }
        }
        o
    }

    /// Serialises pins.
    pub fn serialize_pins(&self) -> String {
        let mut o = String::from("seek-pins\t1\n");
        for p in &self.pins {
            o.push_str(&format!("p\t{}\t{}\n", p.key, p.title));
        }
        o
    }

    /// Loads history and pins from their serialised forms. Malformed lines
    /// are skipped.
    pub fn load(history: &str, pins: &str) -> Usage {
        let mut u = Usage::default();
        let mut lines = history.lines();
        if lines.next().is_some_and(|h| h.starts_with("seek-usage\t")) {
            for line in lines.take(MAX_ITEMS + MAX_QUERIES * MAX_PER_QUERY) {
                let f: Vec<&str> = line.split('\t').collect();
                match f.as_slice() {
                    ["i", k, c, l] => {
                        if let (Ok(c), Ok(l)) = (c.parse(), l.parse()) {
                            u.items.insert((*k).to_string(), Stat { count: c, last: l });
                        }
                    }
                    ["q", q, k, c, l] => {
                        if let (Ok(c), Ok(l)) = (c.parse(), l.parse()) {
                            let list = u.queries.entry((*q).to_string()).or_default();
                            if list.len() < MAX_PER_QUERY {
                                list.push(((*k).to_string(), Stat { count: c, last: l }));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut lines = pins.lines();
        if lines.next().is_some_and(|h| h.starts_with("seek-pins\t")) {
            for line in lines.take(MAX_PINS) {
                if let ["p", k, t] = line.split('\t').collect::<Vec<_>>().as_slice()
                    && !k.is_empty()
                    && !u.is_pinned(k)
                {
                    u.pins.push(Pin { key: (*k).to_string(), title: (*t).to_string() });
                }
            }
        }
        u.evict();
        u
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_700_000_000;

    #[test]
    fn boosts_are_capped_and_decay() {
        let mut u = Usage::default();
        for _ in 0..10_000 {
            u.record("app:code", "co", NOW);
        }
        assert!(u.boost("app:code", NOW) <= MAX_USAGE_BOOST);
        assert!(u.learned("co", "app:code", NOW) <= MAX_LEARN_BOOST);
        assert!(u.learned("c", "app:code", NOW) > 0, "prefixes are learned");
        assert_eq!(u.learned("cox", "app:code", NOW), 0);
        let fresh = u.boost("app:code", NOW);
        let old = u.boost("app:code", NOW + 200 * 86400);
        assert!(old < fresh);
        assert_eq!(u.boost("unknown", NOW), 0);
    }

    #[test]
    fn round_trip_and_forget() {
        let mut u = Usage::default();
        u.record("C:\\a.txt", "a", NOW);
        u.record("app:x", "xy", NOW + 5);
        u.pin("setting:wifi", "Wi-Fi");
        let u2 = Usage::load(&u.serialize_history(), &u.serialize_pins());
        assert_eq!(u2.recent(10), vec!["app:x".to_string(), "C:\\a.txt".to_string()]);
        assert!(u2.is_pinned("setting:wifi"));
        let mut u3 = u2;
        u3.forget("app:x");
        assert_eq!(u3.learned("xy", "app:x", NOW), 0);
        u3.clear_history();
        assert!(u3.is_empty());
        assert!(u3.is_pinned("setting:wifi"));
    }

    #[test]
    fn bounded() {
        let mut u = Usage::default();
        for i in 0..(MAX_ITEMS + 100) {
            u.record(&format!("k{i}"), &format!("q{i}"), NOW + i as i64);
        }
        assert!(u.items.len() <= MAX_ITEMS);
        assert!(u.queries.len() <= MAX_QUERIES);
        let _ = Usage::load("garbage\nmore", "\t\t\t");
        let _ = Usage::load("seek-usage\t1\ni\tk\tNaN\t1\nq\t\t\t\t", "seek-pins\t1\np\t\t");
    }
}
