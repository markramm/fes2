//! Freshness evaluation for meta verification records (`sha256:` current format plus read-only
//! verification of historical `blake3:` records across all target kinds).

use super::{
    compute_blake3_hex, compute_target_hash, legacy_blake3_canonical_json,
    normalized_passage_anchor_text, resolve_doc_field_value, resolve_strict_jcs_field_value,
};
use crate::document::ParsedEntry;
use fes2_model::{
    find_record_item, FesError, ItemKeys, MetaAnchorTarget, MetaKind, MetaRecord, RecordItem,
    SupersededLayerIndex, VerificationStatus,
};

fn stale_removed_field(field: &str, recorded_hash: &str) -> VerificationStatus {
    VerificationStatus::Stale {
        recorded_hash: recorded_hash.to_owned(),
        current_hash: None,
        reason: format!("frontmatter field '{field}' removed since verification"),
    }
}

/// Evaluates a record about one list item. `None` when it is about the whole field.
fn evaluate_item_verification(
    field: &str,
    value: &serde_json::Value,
    record: &MetaRecord,
    recorded_hash: &str,
) -> Option<VerificationStatus> {
    let has_split_item_meta = ["item_id", "source_key", "source_index"]
        .iter()
        .any(|k| record.data.contains_key(*k));
    if field.eq_ignore_ascii_case("sources") && !has_split_item_meta {
        return None;
    }
    let items = value.as_array()?;
    let keys: Vec<ItemKeys> = items.iter().map(|it| ItemKeys::of(field, it)).collect();
    let hash = |i: usize| fes2_model::compute_item_value_hash(field, &items[i]);
    let has_hash = |i: usize| hash(i).is_ok_and(|h| h == recorded_hash);
    let idx = match find_record_item(field, record, &keys, has_hash) {
        RecordItem::NoKey => return None,
        RecordItem::Missing => {
            let key = fes2_model::extract_record_item_key(field, record).unwrap_or_default();
            return Some(VerificationStatus::Stale {
                recorded_hash: recorded_hash.to_owned(),
                current_hash: None,
                reason: format!("item '{key}' removed from '{field}' since verification"),
            });
        }
        RecordItem::Found(idx) => idx,
        // The content that was checked is still there, whichever of the equal items it was.
        RecordItem::Duplicates(equal) => *equal.first()?,
        // Position never decides a match. It only picks which changed item to report.
        RecordItem::Changed(with_key) => {
            let index = record.data.get("source_index");
            let index = index.and_then(serde_json::Value::as_u64);
            *with_key
                .iter()
                .find(|&&i| u64::try_from(i).ok() == index)
                .or_else(|| with_key.first())?
        }
    };
    Some(compare_field_hash(field, hash(idx), recorded_hash))
}

fn evaluate_sha256_field_verification(
    doc: &ParsedEntry,
    field: &str,
    record: &MetaRecord,
    recorded_hash: &str,
) -> VerificationStatus {
    let is_object_split = !doc.fields.contains_key(field)
        && field.contains('.')
        && record
            .data
            .get("source_key")
            .and_then(serde_json::Value::as_str)
            == Some(field);
    let current = if is_object_split {
        let root = field.split('.').next().unwrap_or(field);
        match resolve_strict_jcs_field_value(doc, root) {
            Ok(Some(root_val)) => fes2_model::compute_field_value_hash(root, &root_val),
            Ok(None) => return stale_removed_field(root, recorded_hash),
            Err(err) => Err(err),
        }
    } else {
        let val = match resolve_strict_jcs_field_value(doc, field) {
            Ok(Some(v)) => v,
            Ok(None) => return stale_removed_field(field, recorded_hash),
            Err(err) => {
                return VerificationStatus::Stale {
                    recorded_hash: recorded_hash.to_owned(),
                    current_hash: None,
                    reason: err.message,
                };
            }
        };
        if let Some(status) = evaluate_item_verification(field, &val, record, recorded_hash) {
            return status;
        }
        fes2_model::compute_field_value_hash(field, &val)
    };
    compare_field_hash(field, current, recorded_hash)
}

fn compare_field_hash(
    field: &str,
    current: Result<String, FesError>,
    recorded_hash: &str,
) -> VerificationStatus {
    match current {
        Ok(cur) if cur == recorded_hash => VerificationStatus::Fresh,
        Ok(cur) => VerificationStatus::Stale {
            recorded_hash: recorded_hash.to_owned(),
            current_hash: Some(cur),
            reason: format!("content at 'field:{field}' changed since verification"),
        },
        Err(err) => VerificationStatus::Stale {
            recorded_hash: recorded_hash.to_owned(),
            current_hash: None,
            reason: err.message,
        },
    }
}

fn evaluate_legacy_blake3_field_verification(
    doc: &ParsedEntry,
    field: &str,
    recorded_hash: &str,
) -> VerificationStatus {
    let Some(val) = resolve_doc_field_value(doc, field) else {
        return stale_removed_field(field, recorded_hash);
    };
    let current = compute_blake3_hex(legacy_blake3_canonical_json(val).as_bytes());
    if current == recorded_hash {
        VerificationStatus::Fresh
    } else {
        VerificationStatus::Stale {
            recorded_hash: recorded_hash.to_owned(),
            current_hash: Some(current),
            reason: format!("content at 'field:{field}' changed since verification"),
        }
    }
}

fn evaluate_legacy_blake3_passage_verification(
    doc: &ParsedEntry,
    target: &MetaAnchorTarget,
    record: &MetaRecord,
    recorded_hash: &str,
) -> VerificationStatus {
    match normalized_passage_anchor_text(doc, target, record.quote.as_deref()) {
        Ok(normalized) => {
            let current_hash = compute_blake3_hex(normalized.as_bytes());
            if current_hash == recorded_hash {
                VerificationStatus::Fresh
            } else {
                VerificationStatus::Stale {
                    recorded_hash: recorded_hash.to_owned(),
                    current_hash: Some(current_hash),
                    reason: format!("content at '{}' changed since verification", record.target),
                }
            }
        }
        Err(err) => VerificationStatus::Stale {
            recorded_hash: recorded_hash.to_owned(),
            current_hash: None,
            reason: err.message,
        },
    }
}

/// Evaluates whether a `MetaRecord` verification is still `Fresh` or `Stale` against current `doc`.
pub fn evaluate_verification(doc: &ParsedEntry, record: &MetaRecord) -> Option<VerificationStatus> {
    if record.kind != MetaKind::Verification {
        return None;
    }
    let Some(recorded_hash) = &record.value_hash else {
        return None;
    };
    let Ok(target) = MetaAnchorTarget::parse(&record.target) else {
        return Some(VerificationStatus::Stale {
            recorded_hash: recorded_hash.clone(),
            current_hash: None,
            reason: format!("malformed anchor target '{}'", record.target),
        });
    };
    if matches!(target, MetaAnchorTarget::Entry) && recorded_hash.starts_with("blake3:") {
        let legacy_cur = compute_blake3_hex(doc.raw.as_bytes());
        return if legacy_cur == *recorded_hash {
            Some(VerificationStatus::Fresh)
        } else {
            Some(VerificationStatus::Stale {
                recorded_hash: recorded_hash.clone(),
                current_hash: Some(legacy_cur),
                reason: "content at 'entry' changed since verification".to_owned(),
            })
        };
    }
    if let MetaAnchorTarget::Field(name) = &target {
        if recorded_hash.starts_with("sha256:") {
            return Some(evaluate_sha256_field_verification(
                doc,
                name,
                record,
                recorded_hash,
            ));
        }
        if recorded_hash.starts_with("blake3:") {
            return Some(evaluate_legacy_blake3_field_verification(
                doc,
                name,
                recorded_hash,
            ));
        }
    }
    if matches!(
        target,
        MetaAnchorTarget::Block(_) | MetaAnchorTarget::Heading(_) | MetaAnchorTarget::Quote
    ) && recorded_hash.starts_with("blake3:")
    {
        return Some(evaluate_legacy_blake3_passage_verification(
            doc,
            &target,
            record,
            recorded_hash,
        ));
    }
    match compute_target_hash(doc, &target, record.quote.as_deref()) {
        Ok(current_hash) if &current_hash == recorded_hash => Some(VerificationStatus::Fresh),
        Ok(current_hash) => Some(VerificationStatus::Stale {
            recorded_hash: recorded_hash.clone(),
            current_hash: Some(current_hash),
            reason: format!("content at '{}' changed since verification", record.target),
        }),
        Err(err) => Some(VerificationStatus::Stale {
            recorded_hash: recorded_hash.clone(),
            current_hash: None,
            reason: err.message,
        }),
    }
}

/// Evaluates whether a `MetaRecord` verification is still `Fresh` or `Stale` against current `doc`
/// and any superseded derived `layer_hash`es recorded in `.kb/artifacts/manifest.jsonl`.
pub fn evaluate_verification_with_superseded_layers(
    doc: &ParsedEntry,
    record: &MetaRecord,
    superseded_layers: Option<&SupersededLayerIndex>,
) -> Option<VerificationStatus> {
    let status = evaluate_verification(doc, record)?;
    if !matches!(status, VerificationStatus::Fresh) {
        return Some(status);
    }
    let Some(idx) = superseded_layers.filter(|m| !m.is_empty()) else {
        return Some(status);
    };
    let layer_hash = record
        .data
        .get("layer_hash")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let Some(layer_raw) = layer_hash else {
        return Some(status);
    };
    let source_hash = record
        .data
        .get("source_hash")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(newer_layer) = idx.replacement_for(source_hash, layer_raw) {
        return Some(VerificationStatus::Stale {
            recorded_hash: layer_raw.to_owned(),
            current_hash: Some(newer_layer.to_owned()),
            reason: format!(
                "anchored artifact layer_hash '{layer_raw}' was superseded by '{newer_layer}'"
            ),
        });
    }
    Some(status)
}
