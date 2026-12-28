//! [`EntryKey`]: which entry, in which KB.

use std::fmt;

/// One entry in one KB.
///
/// An id is only unique inside its KB, so anything that tracks entries across KBs (graph
/// walks, queue lookups, epistemic status) keys them by both. Keys order by KB, then id.
///
/// The id is kept as written. It is not checked against the [`crate::EntryId`] rules, because
/// keys also name entries the index holds under ids that newer rules would refuse.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EntryKey {
    pub kb: String,
    pub id: String,
}

impl EntryKey {
    pub fn new(kb: impl Into<String>, id: impl Into<String>) -> Self {
        Self {
            kb: kb.into(),
            id: id.into(),
        }
    }
}

/// Writes the key as the qualified handle `kb:id`.
impl fmt::Display for EntryKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.kb, self.id)
    }
}

#[cfg(test)]
mod tests {
    use super::EntryKey;

    #[test]
    fn keys_order_by_kb_then_id() {
        let mut keys = [
            EntryKey::new("b", "a"),
            EntryKey::new("a", "z"),
            EntryKey::new("a", "b"),
        ];
        keys.sort();
        let shown: Vec<String> = keys.iter().map(ToString::to_string).collect();
        assert_eq!(shown, ["a:b", "a:z", "b:a"]);
    }
}
