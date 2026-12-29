//! An entry id's file name under `.kb/meta/`, written from the format (Pyrite's ADR-0055, 3.2).

use unicase::UniCase;

const FNV_OFFSET: u128 = 0x6C62_272E_07BB_0142_62B8_2175_6295_C58D;
const FNV_PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013B;
const SUFFIX: &str = ".jsonl";

/// What a ledger's file name says about the entry it belongs to.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LedgerName {
    /// The name spells the id.
    Direct(String),
    /// The name holds a hash of the id, which only an index can resolve.
    Hashed,
    /// No id has this name.
    Refused,
}

/// The ledger name of `id`.
pub(crate) fn ledger_name(id: &str) -> String {
    let direct = id.replace('%', "%25").replace('/', "%2F");
    if id.len() <= 180 && direct.len() + SUFFIX.len() <= 240 && !has_hashed_tail(&direct) {
        return direct + SUFFIX;
    }
    let prefix: String = id
        .chars()
        .take(96)
        .map(|c| if c == '/' { '-' } else { c })
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .collect();
    let prefix = match prefix.trim_end_matches(['-', '.']) {
        "" => "entry",
        kept => kept,
    };
    format!("{prefix}--h{:032x}{SUFFIX}", fnv1a_128(id.as_bytes()))
}

/// Read a ledger name back.
pub(crate) fn read_ledger_name(name: &str) -> LedgerName {
    let Some(stem) = name.strip_suffix(SUFFIX).filter(|stem| !stem.is_empty()) else {
        return LedgerName::Refused;
    };
    if has_hashed_tail(stem) {
        return LedgerName::Hashed;
    }
    let other_escape = stem
        .split('%')
        .skip(1)
        .any(|after| !after.starts_with("25") && !after.starts_with("2F"));
    if other_escape || stem.contains('/') {
        return LedgerName::Refused;
    }
    let id = stem.replace("%2F", "/").replace("%25", "%");
    if ledger_name(&id) == name {
        LedgerName::Direct(id)
    } else {
        LedgerName::Refused
    }
}

/// Whether two ids share one ledger on a filesystem that ignores letter case: their names are
/// equal after full Unicode case folding.
pub(crate) fn same_ledger(a: &str, b: &str) -> bool {
    let folded = |id: &str| UniCase::unicode(ledger_name(id)).to_folded_case();
    folded(a) == folded(b)
}

fn has_hashed_tail(name: &str) -> bool {
    name.rsplit_once("--h")
        .is_some_and(|(_, tail)| tail.len() == 32 && tail.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn fnv1a_128(bytes: &[u8]) -> u128 {
    bytes.iter().fold(FNV_OFFSET, |hash, byte| {
        (hash ^ u128::from(*byte)).wrapping_mul(FNV_PRIME)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_folding_is_not_lower_casing() {
        assert!(same_ledger("Straße", "STRASSE"));
        assert!(same_ledger("ΌΣΟΣ", "όσος"));
        // Cherokee folds to upper case, and dotless i folds to itself.
        assert!(same_ledger("\u{ab70}", "\u{13a0}"));
        assert!(!same_ledger("ı", "i"));
    }

    #[test]
    fn an_empty_prefix_becomes_entry() {
        let name = ledger_name(&"é".repeat(100));
        assert!(name.starts_with("entry--h"), "{name}");
        assert_eq!(read_ledger_name(&name), LedgerName::Hashed);
    }
}
