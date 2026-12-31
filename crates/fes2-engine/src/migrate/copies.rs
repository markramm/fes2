//! Merges two copies of one ledger, for `fes migrate --out` into a directory used before.
//!
//! Lines are only added at the end of the output's copy (ADR-0055 3.2, "Append-only"). The entry
//! file there is replaced by the source's, so each record in force in the source must be in force
//! in the output too. Where something there retired or changed one, a new record gives it again.

use crate::meta::inline_ledger::{
    end_last_line, is_restatement, source_key, unused_id, RESTATED_ID_PREFIX,
};
use crate::migrate::merge::{data_in_shared_shape, is_same_move, live_ids, slots, Slot};
use fes2_model::{
    is_inlined_marker, live_meta_records, parse_meta_jsonl_bytes_tolerant, FesError, MetaRecord,
};
use fes2_patch::encode_meta_jsonl_line;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// The output's copy of a ledger with what it lacked from the source's copy.
pub(crate) struct MergedCopy {
    pub(crate) bytes: Vec<u8>,
    /// Whether a line of the source was added, and not only records that give a value again.
    pub(crate) carried: bool,
    /// For each record in force in the source, the id of the one that stands for it here.
    pub(crate) standing: BTreeMap<String, String>,
}

/// Adds to `output`, a copy of a ledger, what it lacks from `source`, another copy of it.
pub(crate) fn merge_ledger_copies(output: &[u8], source: &[u8]) -> Result<MergedCopy, FesError> {
    let from = parse_meta_jsonl_bytes_tolerant(source);
    let in_force = live_ids(&from.active_records);
    let unread: BTreeSet<usize> = from.skipped_lines.iter().map(|l| l.line_number).collect();
    let mut merge = Merge::new(output, &from.all_records);
    let mut done: BTreeSet<String> = BTreeSet::new();
    for (idx, line) in source.split(|b| *b == b'\n').enumerate() {
        let line = line.trim_ascii();
        if line.is_empty() {
            continue;
        }
        let alone = parse_meta_jsonl_bytes_tolerant(line);
        match alone.all_records.first() {
            Some(rec) if !unread.contains(&(idx + 1)) => {
                if !done.insert(rec.id.clone()) {
                    continue;
                }
                if in_force.contains(&rec.id) {
                    merge.give(rec, line)?;
                    continue;
                }
                if merge.held.iter().any(|r| r.id == rec.id) {
                    continue;
                }
            }
            _ if output
                .split(|b| *b == b'\n')
                .any(|l| l.trim_ascii() == line) =>
            {
                continue
            }
            _ => {}
        }
        merge.carry(line);
        if alone.ended_at_delete_boundary {
            merge.live.clear();
            merge.unpaired.clear();
            merge.deleted = true;
        }
    }
    Ok(merge.out)
}

struct Merge {
    /// The records of the output before the merge.
    held: Vec<MetaRecord>,
    /// Those of them still in force.
    live: BTreeSet<String>,
    /// Records in force under an id the source lacks: each can be the same move under another id.
    unpaired: Vec<usize>,
    inlined: BTreeSet<String>,
    ids: BTreeSet<String>,
    /// What the added records give. A later record of the source for the same place has to follow.
    given: BTreeSet<Slot>,
    /// Whether a deletion marker was added, which retires every record before it.
    deleted: bool,
    out: MergedCopy,
}

impl Merge {
    fn new(output: &[u8], source: &[MetaRecord]) -> Self {
        let ledger = parse_meta_jsonl_bytes_tolerant(output);
        let live = live_ids(&ledger.active_records);
        let held = ledger.all_records;
        let source_ids: BTreeSet<&str> = source.iter().map(|r| r.id.as_str()).collect();
        let unpaired = (0..held.len())
            .filter(|&pos| {
                let id = held[pos].id.as_str();
                live.contains(id) && !source_ids.contains(id)
            })
            .collect();
        let inlined = held
            .iter()
            .filter(|r| is_inlined_marker(r))
            .filter_map(|r| r.data.get("inlined").and_then(Value::as_array))
            .flatten()
            .filter_map(|id| id.as_str().map(str::to_owned))
            .collect();
        let ids = held.iter().chain(source).map(|r| r.id.clone()).collect();
        Self {
            held,
            live,
            unpaired,
            inlined,
            ids,
            given: BTreeSet::new(),
            deleted: false,
            out: MergedCopy {
                bytes: output.to_vec(),
                carried: false,
                standing: BTreeMap::new(),
            },
        }
    }

    /// Makes the value of `rec`, which is in force in the source, the one in force here.
    fn give(&mut self, rec: &MetaRecord, line: &[u8]) -> Result<(), FesError> {
        let latest = self.latest_copy(rec);
        let stands = match latest {
            Some(pos) if self.live.contains(&self.held[pos].id) => Some(pos),
            _ => self.same_move(rec),
        };
        let places = slot_keys(rec);
        if let Some(pos) = stands {
            let id = self.held[pos].id.clone();
            if gives_the_same(&self.held[pos], rec)
                && !places.iter().any(|p| self.given.contains(p))
            {
                self.out.standing.insert(rec.id.clone(), id);
                return Ok(());
            }
            return self.give_again(rec, id, places);
        }
        let Some(pos) = latest else {
            self.given.extend(places);
            self.out.standing.insert(rec.id.clone(), rec.id.clone());
            self.carry(line);
            return Ok(());
        };
        // A record that someone replaced or deleted here by hand stays out of force.
        let id = self.held[pos].id.clone();
        if self.deleted || self.inlined.contains(&id) {
            return self.give_again(rec, id, places);
        }
        Ok(())
    }

    /// The position of `rec` here, or of the last record that a tool replaced it with.
    fn latest_copy(&self, rec: &MetaRecord) -> Option<usize> {
        let mut at = self.held.iter().position(|r| r.id == rec.id)?;
        for pos in at + 1..self.held.len() {
            let next = &self.held[pos];
            let by_tool = is_restatement(next) || next.author == "fes-migrate";
            if by_tool && next.supersedes.as_deref() == Some(self.held[at].id.as_str()) {
                at = pos;
            }
        }
        Some(at)
    }

    fn same_move(&mut self, rec: &MetaRecord) -> Option<usize> {
        // A record that also retires another one here has to be added itself.
        if rec
            .supersedes
            .as_ref()
            .is_some_and(|id| self.live.contains(id))
        {
            return None;
        }
        let at = self
            .unpaired
            .iter()
            .position(|&pos| is_same_move(&self.held[pos], rec))?;
        Some(self.unpaired.remove(at))
    }

    fn give_again(
        &mut self,
        rec: &MetaRecord,
        over: String,
        places: Vec<Slot>,
    ) -> Result<(), FesError> {
        let mut new = rec.clone();
        let hash = rec.value_hash.as_deref().unwrap_or_default();
        let digest = blake3::hash(format!("{over}\n{hash}").as_bytes()).to_hex();
        new.id = unused_id(
            &mut self.ids,
            format!("{RESTATED_ID_PREFIX}{}", &digest[..16]),
        );
        new.supersedes = Some(over);
        self.given.extend(places);
        self.out.standing.insert(rec.id.clone(), new.id.clone());
        end_last_line(&mut self.out.bytes);
        self.out
            .bytes
            .extend_from_slice(encode_meta_jsonl_line(&new)?.as_bytes());
        Ok(())
    }

    fn carry(&mut self, line: &[u8]) {
        end_last_line(&mut self.out.bytes);
        self.out.bytes.extend_from_slice(line);
        self.out.bytes.push(b'\n');
        self.out.carried = true;
    }
}

/// Changes `records`, planned for the ledger `source`, to name the records that stand for the same
/// ones in its copy `output`, and gives each an id not used there.
pub(crate) fn fit_records_to_copy(
    records: &mut [MetaRecord],
    output: &[u8],
    source: &[u8],
) -> Result<(), FesError> {
    let mut standing = merge_ledger_copies(output, source)?.standing;
    let mut ids: BTreeSet<String> = parse_meta_jsonl_bytes_tolerant(output)
        .all_records
        .into_iter()
        .map(|r| r.id)
        .collect();
    for rec in records {
        if let Some(id) = rec.supersedes.as_mut() {
            if let Some(here) = standing.get(id) {
                id.clone_from(here);
            }
        }
        if let Some(Value::Array(named)) = rec.data.get_mut("inlined") {
            for id in named {
                if let Some(here) = id.as_str().and_then(|i| standing.get(i)) {
                    *id = Value::String(here.clone());
                }
            }
        }
        let new_id = unused_id(&mut ids, rec.id.clone());
        standing.insert(std::mem::replace(&mut rec.id, new_id.clone()), new_id);
    }
    Ok(())
}

/// `true` when readers get the same values, checked against the same hashes, from both ledgers.
pub(crate) fn same_values_in_force(a: &[u8], b: &[u8]) -> bool {
    let in_force = |raw: &[u8]| {
        let mut by_slot: BTreeMap<Slot, Vec<MetaRecord>> = BTreeMap::new();
        for rec in live_meta_records(&parse_meta_jsonl_bytes_tolerant(raw).active_records) {
            for slot in slot_keys(rec) {
                by_slot.entry(slot).or_default().push(MetaRecord {
                    id: String::new(),
                    ts: chrono::DateTime::UNIX_EPOCH,
                    supersedes: None,
                    data: data_in_shared_shape(rec),
                    ..rec.clone()
                });
            }
        }
        by_slot
    };
    in_force(a) == in_force(b)
}

fn gives_the_same(held: &MetaRecord, rec: &MetaRecord) -> bool {
    (rec.value_hash.is_none() || held.value_hash == rec.value_hash)
        && data_in_shared_shape(held) == data_in_shared_shape(rec)
}

/// The places whose value depends on the order of the records that give it.
fn slot_keys(rec: &MetaRecord) -> Vec<Slot> {
    let keys = slots(rec);
    if keys.is_empty() {
        let place = source_key(rec).unwrap_or(&rec.id);
        return vec![(place.to_owned(), None, None)];
    }
    keys
}
