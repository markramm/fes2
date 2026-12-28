//! `--sort`: parses the sort key and orders candidates by score, date, modification time,
//! importance, title, id, a protocol value or a frontmatter field.
//!
//! Ties are broken by score, then KB name, then entry id, so the order is the same on every run.

use crate::query::facets::load_scalar_sort_map;
use crate::query::protocol::ProtocolWherePlan;
use crate::query::protocol_agg::{parse_protocol_sort, sort_by_protocol, ProtocolSortTarget};
use crate::query::validate_protocol::{
    any_searched_kb_binds_protocol, is_declared_nested_object_path, protocol_sort_target_table,
};
use crate::schema::sql::SqliteIndex;
use fes2_model::{EntryKey, ErrorCode, FesError, KbSchema};
use std::cmp::Ordering;
use std::collections::BTreeMap;

#[derive(Clone)]
pub(crate) struct CandidateRow {
    pub entry_rowid: i64,
    pub kb: String,
    pub id: String,
    pub title: String,
    pub entry_type: String,
    pub rel_path: String,
    pub content_hash: String,
    pub summary: Option<String>,
    pub mtime_ns: i64,
    pub score: Option<f64>,
    pub fts_expr: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SortSpec {
    ScoreDesc,
    ScoreAsc,
    DateDesc,
    DateAsc,
    MtimeDesc,
    MtimeAsc,
    ImportanceDesc,
    ImportanceAsc,
    TitleAsc,
    TitleDesc,
    IdAsc,
    IdDesc,
    Protocol {
        target: ProtocolSortTarget,
        desc: bool,
    },
    ScalarField {
        field: String,
        desc: bool,
    },
}

fn parse_dotted_scalar_sort(s: &str) -> Option<(String, bool)> {
    let (base, desc) = if let Some(rest) = s.strip_prefix('-') {
        (rest.trim(), true)
    } else if let Some(rest) = s.strip_prefix("desc:") {
        (rest.trim(), true)
    } else if let Some(rest) = s.strip_prefix("asc:") {
        (rest.trim(), false)
    } else if let Some((head, dir)) = s.rsplit_once(':') {
        if dir.eq_ignore_ascii_case("desc") {
            (head.trim(), true)
        } else if dir.eq_ignore_ascii_case("asc") {
            (head.trim(), false)
        } else {
            return None;
        }
    } else {
        (s, false)
    };
    if !base.contains('.') {
        return None;
    }
    let valid = base.split('.').all(|seg| {
        !seg.is_empty()
            && seg
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    });
    valid.then(|| (base.to_owned(), desc))
}

pub(crate) fn parse_sort_spec_with_schemas(
    raw: Option<&str>,
    searched: &[String],
    schemas: Option<&BTreeMap<&str, &KbSchema>>,
) -> Result<SortSpec, FesError> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(SortSpec::ScoreDesc);
    };
    let dotted_candidate = parse_dotted_scalar_sort(s);
    if let Some(proto) = parse_protocol_sort(s) {
        if let Some((ref field, desc)) = dotted_candidate {
            if is_declared_nested_object_path(searched, schemas, field) {
                match &proto {
                    Ok((target, _)) => {
                        let table = protocol_sort_target_table(target);
                        if !any_searched_kb_binds_protocol(searched, schemas, table) {
                            return Ok(SortSpec::ScalarField {
                                field: field.clone(),
                                desc,
                            });
                        }
                    }
                    Err(_) => {
                        return Ok(SortSpec::ScalarField {
                            field: field.clone(),
                            desc,
                        });
                    }
                }
            }
        }
        return proto.map(|(target, desc)| SortSpec::Protocol { target, desc });
    }
    match s.to_ascii_lowercase().as_str() {
        "score" | "score:desc" | "-score" | "desc:score" => Ok(SortSpec::ScoreDesc),
        "score:asc" | "asc:score" => Ok(SortSpec::ScoreAsc),
        "date" | "date:desc" | "-date" | "desc:date" => Ok(SortSpec::DateDesc),
        "date:asc" | "asc:date" => Ok(SortSpec::DateAsc),
        "mtime" | "mtime:desc" | "-mtime" | "desc:mtime" | "updated" | "updated:desc"
        | "-updated" | "desc:updated" => Ok(SortSpec::MtimeDesc),
        "mtime:asc" | "asc:mtime" | "updated:asc" | "asc:updated" => Ok(SortSpec::MtimeAsc),
        "importance" | "importance:desc" | "-importance" | "desc:importance" => {
            Ok(SortSpec::ImportanceDesc)
        }
        "importance:asc" | "asc:importance" => Ok(SortSpec::ImportanceAsc),
        "title" | "title:asc" | "asc:title" => Ok(SortSpec::TitleAsc),
        "title:desc" | "-title" | "desc:title" => Ok(SortSpec::TitleDesc),
        "id" | "id:asc" | "asc:id" => Ok(SortSpec::IdAsc),
        "id:desc" | "-id" | "desc:id" => Ok(SortSpec::IdDesc),
        _ => {
            if let Some((field, desc)) = parse_dotted_scalar_sort(s) {
                return Ok(SortSpec::ScalarField { field, desc });
            }
            Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "unsupported sort '{s}'; expected score, date[:asc|:desc], mtime[:asc|:desc], updated[:asc|:desc], importance[:asc|:desc], title[:asc|:desc], or id[:asc|:desc] (also -field, asc:field, desc:field)"
                ),
            ))
        }
    }
}

pub(crate) fn sort_filtered_candidates(
    index: &SqliteIndex,
    searched: &[String],
    plan: &ProtocolWherePlan,
    spec: SortSpec,
    filtered: &mut [(CandidateRow, Option<fes2_model::EpistemicState>)],
) -> Result<(), FesError> {
    match spec {
        SortSpec::ScoreDesc => Ok(()),
        SortSpec::ScoreAsc => {
            filtered.sort_by(|(a, _), (b, _)| {
                cmp_opt_ord(a.score.map(OrdF64), b.score.map(OrdF64), false)
                    .then_with(|| a.kb.cmp(&b.kb))
                    .then_with(|| a.id.cmp(&b.id))
            });
            Ok(())
        }
        SortSpec::DateDesc | SortSpec::DateAsc => {
            let map = load_scalar_sort_map(index, searched, "date")?;
            let desc = matches!(spec, SortSpec::DateDesc);
            filtered.sort_by(|(a, _), (b, _)| {
                let da = map
                    .get(&EntryKey::new(a.kb.clone(), a.id.clone()))
                    .map(|(t, _)| t.as_str())
                    .filter(|s| !s.trim().is_empty());
                let db = map
                    .get(&EntryKey::new(b.kb.clone(), b.id.clone()))
                    .map(|(t, _)| t.as_str())
                    .filter(|s| !s.trim().is_empty());
                cmp_opt_ord(da, db, desc).then_with(|| cmp_tie_break(a, b))
            });
            Ok(())
        }
        SortSpec::MtimeDesc | SortSpec::MtimeAsc => {
            let desc = matches!(spec, SortSpec::MtimeDesc);
            filtered.sort_by(|(a, _), (b, _)| {
                let ord = a.mtime_ns.cmp(&b.mtime_ns);
                let directed = if desc { ord.reverse() } else { ord };
                directed.then_with(|| cmp_tie_break(a, b))
            });
            Ok(())
        }
        SortSpec::ImportanceDesc | SortSpec::ImportanceAsc => {
            let map = load_scalar_sort_map(index, searched, "importance")?;
            let desc = matches!(spec, SortSpec::ImportanceDesc);
            filtered.sort_by(|(a, _), (b, _)| {
                let na = map
                    .get(&EntryKey::new(a.kb.clone(), a.id.clone()))
                    .and_then(|(t, n)| {
                        n.or_else(|| t.parse::<f64>().ok().filter(|v| v.is_finite()))
                            .map(OrdF64)
                    });
                let nb = map
                    .get(&EntryKey::new(b.kb.clone(), b.id.clone()))
                    .and_then(|(t, n)| {
                        n.or_else(|| t.parse::<f64>().ok().filter(|v| v.is_finite()))
                            .map(OrdF64)
                    });
                cmp_opt_ord(na, nb, desc).then_with(|| cmp_tie_break(a, b))
            });
            Ok(())
        }
        SortSpec::TitleAsc | SortSpec::TitleDesc => {
            let desc = matches!(spec, SortSpec::TitleDesc);
            filtered.sort_by(|(a, _), (b, _)| {
                let ord = a
                    .title
                    .to_ascii_lowercase()
                    .cmp(&b.title.to_ascii_lowercase())
                    .then_with(|| a.title.cmp(&b.title));
                let directed = if desc { ord.reverse() } else { ord };
                directed.then_with(|| cmp_tie_break(a, b))
            });
            Ok(())
        }
        SortSpec::IdAsc | SortSpec::IdDesc => {
            let desc = matches!(spec, SortSpec::IdDesc);
            filtered.sort_by(|(a, _), (b, _)| {
                let ord = a.id.cmp(&b.id);
                let directed = if desc { ord.reverse() } else { ord };
                directed.then_with(|| a.kb.cmp(&b.kb))
            });
            Ok(())
        }
        SortSpec::Protocol { target, desc } => {
            sort_by_protocol(index, searched, plan, &target, desc, filtered)
        }
        SortSpec::ScalarField { field, desc } => {
            sort_by_scalar_field(index, searched, &field, desc, filtered)
        }
    }
}

fn sort_by_scalar_field(
    index: &SqliteIndex,
    searched: &[String],
    field: &str,
    desc: bool,
    filtered: &mut [(CandidateRow, Option<fes2_model::EpistemicState>)],
) -> Result<(), FesError> {
    let map = load_scalar_sort_map(index, searched, field)?;
    filtered.sort_by(|(a, _), (b, _)| {
        let va = map
            .get(&EntryKey::new(a.kb.clone(), a.id.clone()))
            .filter(|(t, n)| n.is_some() || !t.trim().is_empty());
        let vb = map
            .get(&EntryKey::new(b.kb.clone(), b.id.clone()))
            .filter(|(t, n)| n.is_some() || !t.trim().is_empty());
        let ord = match (va, vb) {
            (Some((_, Some(na))), Some((_, Some(nb)))) => {
                cmp_opt_ord(Some(OrdF64(*na)), Some(OrdF64(*nb)), desc)
            }
            (Some((ta, _)), Some((tb, _))) => cmp_opt_ord(
                (!ta.trim().is_empty()).then_some(ta.as_str()),
                (!tb.trim().is_empty()).then_some(tb.as_str()),
                desc,
            ),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        };
        ord.then_with(|| cmp_tie_break(a, b))
    });
    Ok(())
}

#[derive(Clone, Copy)]
pub(crate) struct OrdF64(pub(crate) f64);

impl PartialEq for OrdF64 {
    fn eq(&self, other: &Self) -> bool {
        self.0.total_cmp(&other.0) == Ordering::Equal
    }
}
impl Eq for OrdF64 {}
impl PartialOrd for OrdF64 {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for OrdF64 {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.total_cmp(&other.0)
    }
}

pub(crate) fn cmp_opt_ord<T: Ord>(a: Option<T>, b: Option<T>, desc: bool) -> Ordering {
    match (a, b) {
        (Some(x), Some(y)) => {
            if desc {
                y.cmp(&x)
            } else {
                x.cmp(&y)
            }
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

pub(crate) fn cmp_tie_break(a: &CandidateRow, b: &CandidateRow) -> Ordering {
    cmp_opt_ord(a.score.map(OrdF64), b.score.map(OrdF64), true)
        .then_with(|| a.kb.cmp(&b.kb))
        .then_with(|| a.id.cmp(&b.id))
}
