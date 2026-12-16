use crate::queries::{
    positive_topic_specs, true_negative_queries, EvalFilterSpec, EvalQuery, TopicSpec,
};
use fes2_patch::{create_entry_markdown, NewEntrySpec};
use serde_json::json;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const KB_COUNTS: [(&str, usize); 4] = [
    ("domain", 10_000),
    ("timeline", 8_000),
    ("research", 6_000),
    ("draft", 4_000),
];

const STATES: [&str; 12] = [
    "TX", "PA", "AZ", "OH", "MI", "NC", "GA", "WA", "CO", "VA", "OR", "MN",
];

const TAGS: [&str; 12] = [
    "infrastructure",
    "procurement",
    "audit",
    "transit",
    "zoning",
    "water",
    "energy",
    "permit",
    "telemetry",
    "governance",
    "conduit",
    "bond",
];

const STATUSES: [&str; 5] = ["open", "verified", "supported", "contested", "draft"];

const ORG_ADJ: [&str; 8] = [
    "Meridian",
    "Northstar",
    "Silvergate",
    "Keystone",
    "Clearwater",
    "Cedarwood",
    "Ironbridge",
    "Pinecrest",
];

const ORG_NOUN: [&str; 8] = [
    "Conduit Authority",
    "Civic Transit",
    "Logistics LLC",
    "Water District",
    "Grid Cooperative",
    "Harbor Commission",
    "Port Partners",
    "Capital Advisors",
];

const SUBJECTS: [&str; 10] = [
    "acoustic bridge telemetry calibration across district corridors",
    "regional conduit bond reserve ratio and trustee fee review",
    "culvert inspection scheduling along coastal floodgates",
    "municipal fleet dispatch licensing and hardware procurement",
    "stormwater drainage engineering survey and basin mapping",
    "transit farebox maintenance cycle and route ridership summary",
    "substation transformer load balancing across county feeders",
    "zoning parcel boundary update and hearing docket archive",
    "public works asphalt batch testing and unit price tabulation",
    "interagency docket filing schedule and exhibit indexing",
];

const DEEP_PREAMBLE: &str = "Section 1: Administrative Background and Procedural Scope. \
This working file compiles standard quarterly filings, routine municipal correspondence, \
fiscal calendar milestones, and statutory cross-references maintained by regional staff. \
Standard accounting conventions apply across all budget categories, including capital \
reserves, debt-service schedules, routine maintenance allocations, and recurring vendor \
deliverables. Earlier memoranda established baseline reporting intervals, sign-off \
authorities, and document retention rules for regional archives.\n\n\
Section 2: Baseline Inventory and Routine Schedules. \
Routine quarterly inspections occurred on schedule during the prior fiscal period across \
all twelve regional districts without interruption to standard transit, water, or grid \
operations. Standard procurement ledgers reflect normal seasonal variance in materials \
pricing, labor hours, and routine contractor invoicing across scheduled repair windows.\n\n\
Section 3: Detailed Findings. ";

#[derive(Clone)]
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn pick<'a>(&mut self, items: &'a [&'a str]) -> &'a str {
        let idx = (self.next_u64() as usize) % items.len();
        items[idx]
    }
}

pub fn generate_corpus(corpus_root: &Path, queries_out: &Path) -> Result<usize, String> {
    fs::create_dir_all(corpus_root).map_err(|e| format!("mkdir corpus: {e}"))?;
    write_library_toml(corpus_root)?;
    write_kb_yamls(corpus_root)?;

    let topics = positive_topic_specs();
    let mut planted_by_kb: BTreeMap<String, Vec<PlantedEntry>> = BTreeMap::new();
    let mut eval_queries = Vec::with_capacity(60);

    for topic in &topics {
        let mut qrels = BTreeMap::new();
        let pid = format!("{}-primary", topic.query_id.to_ascii_lowercase());
        let sid = format!("{}-secondary", topic.query_id.to_ascii_lowercase());
        qrels.insert(format!("{}:{pid}", topic.kb), 2);
        qrels.insert(format!("{}:{sid}", topic.kb), 1);

        let p_body = if topic.deep_passage {
            format!("{DEEP_PREAMBLE}{}", topic.primary_body)
        } else {
            topic.primary_body.to_owned()
        };

        let list = planted_by_kb.entry(topic.kb.to_owned()).or_default();
        list.push(PlantedEntry {
            id: pid,
            title: topic.primary_title.to_owned(),
            entry_type: topic.entry_type.to_owned(),
            us_state: topic.us_state.to_owned(),
            status: topic.status.to_owned(),
            date: topic.date.to_owned(),
            tag: topic.tag.to_owned(),
            body: p_body,
        });
        list.push(PlantedEntry {
            id: sid,
            title: topic.secondary_title.to_owned(),
            entry_type: topic.entry_type.to_owned(),
            us_state: topic.us_state.to_owned(),
            status: topic.status.to_owned(),
            date: topic.date.to_owned(),
            tag: topic.tag.to_owned(),
            body: topic.secondary_body.to_owned(),
        });
        if let Some(d_body) = topic.distractor_body {
            let did = format!("{}-distractor", topic.query_id.to_ascii_lowercase());
            list.push(PlantedEntry {
                id: did,
                title: format!("Historical archive: {}", topic.query_text),
                entry_type: topic.entry_type.to_owned(),
                us_state: alt_state(topic.us_state).to_owned(),
                status: "verified".to_owned(),
                date: "2021-05-10".to_owned(),
                tag: topic.tag.to_owned(),
                body: d_body.to_owned(),
            });
        }
        eval_queries.push(build_eval_query(topic, qrels));
    }

    eval_queries.extend(true_negative_queries());
    let mut rng = Rng(2026_1216);
    let mut total_entries = 0usize;
    let mut incremental_targets = Vec::new();

    for (kb, count) in KB_COUNTS {
        let kb_dir = corpus_root.join(kb);
        let planted = planted_by_kb.get(kb).map(Vec::as_slice).unwrap_or(&[]);
        total_entries += write_kb_entries(
            &kb_dir,
            kb,
            count,
            planted,
            &mut rng,
            &mut incremental_targets,
        )?;
    }

    let q_json = serde_json::to_string_pretty(&eval_queries)
        .map_err(|e| format!("serialize queries: {e}"))?;
    fs::write(queries_out, q_json).map_err(|e| format!("write queries: {e}"))?;

    let inc_path = corpus_root.join("incremental_10.json");
    let inc_json = serde_json::to_string_pretty(&incremental_targets)
        .map_err(|e| format!("serialize incremental: {e}"))?;
    fs::write(inc_path, inc_json).map_err(|e| format!("write incremental: {e}"))?;

    Ok(total_entries)
}

pub fn mutate_10_entries(corpus_root: &Path, round: usize) -> Result<usize, String> {
    let inc_path = corpus_root.join("incremental_10.json");
    let raw = fs::read_to_string(&inc_path).map_err(|e| format!("read incremental list: {e}"))?;
    let paths: Vec<PathBuf> =
        serde_json::from_str(&raw).map_err(|e| format!("parse incremental list: {e}"))?;
    for (idx, p) in paths.iter().take(10).enumerate() {
        let mut content = fs::read_to_string(p).map_err(|e| format!("read target: {e}"))?;
        content.push_str(&format!(
            "\nIncremental benchmark revision round {round} entry {idx}.\n"
        ));
        fs::write(p, content).map_err(|e| format!("write target: {e}"))?;
    }
    Ok(paths.len().min(10))
}

struct PlantedEntry {
    id: String,
    title: String,
    entry_type: String,
    us_state: String,
    status: String,
    date: String,
    tag: String,
    body: String,
}

fn build_eval_query(topic: &TopicSpec, qrels: BTreeMap<String, u8>) -> EvalQuery {
    let mut where_pairs = Vec::new();
    if topic.filter_state {
        where_pairs.push(("us_state".to_owned(), topic.us_state.to_owned()));
        where_pairs.push(("status".to_owned(), topic.status.to_owned()));
    }
    EvalQuery {
        id: topic.query_id.to_owned(),
        category: topic.category,
        text: topic.query_text.to_owned(),
        filters: EvalFilterSpec {
            kbs: if topic.filter_kb {
                vec![topic.kb.to_owned()]
            } else {
                Vec::new()
            },
            entry_types: if topic.filter_type {
                vec![topic.entry_type.to_owned()]
            } else {
                Vec::new()
            },
            tags: if topic.filter_tag {
                vec![topic.tag.to_owned()]
            } else {
                Vec::new()
            },
            where_pairs,
            since: topic.filter_since.map(str::to_owned),
            until: topic.filter_until.map(str::to_owned),
        },
        qrels,
        deep_passage: topic.deep_passage,
    }
}

fn write_kb_entries(
    kb_dir: &Path,
    kb: &str,
    count: usize,
    planted: &[PlantedEntry],
    rng: &mut Rng,
    incremental_targets: &mut Vec<PathBuf>,
) -> Result<usize, String> {
    let entries_dir = kb_dir.join("entries");
    fs::create_dir_all(&entries_dir).map_err(|e| format!("mkdir entries: {e}"))?;
    let mut written = 0usize;

    for item in planted {
        let mut fields = BTreeMap::new();
        fields.insert("status".to_owned(), json!(item.status));
        fields.insert("us_state".to_owned(), json!(item.us_state));
        fields.insert("date".to_owned(), json!(item.date));
        let md = create_entry_markdown(&NewEntrySpec {
            id: &item.id,
            title: &item.title,
            entry_type: &item.entry_type,
            summary: Some(&format!(
                "Evaluated {} record in {}",
                item.entry_type, item.us_state
            )),
            tags: std::slice::from_ref(&item.tag),
            fields: &fields,
            body: &item.body,
        });
        let shard = written / 500;
        let shard_dir = entries_dir.join(format!("b{shard:02}"));
        fs::create_dir_all(&shard_dir).map_err(|e| format!("mkdir shard: {e}"))?;
        fs::write(shard_dir.join(format!("{}.md", item.id)), md)
            .map_err(|e| format!("write planted: {e}"))?;
        written += 1;
    }

    let mut seq = 0usize;
    while written < count {
        seq += 1;
        let shard = written / 500;
        let shard_dir = entries_dir.join(format!("b{shard:02}"));
        if written.is_multiple_of(500) || !shard_dir.exists() {
            fs::create_dir_all(&shard_dir).map_err(|e| format!("mkdir shard: {e}"))?;
        }
        let eid = format!("{kb}-{seq:05}");
        let md = render_filler_entry(kb, &eid, seq, rng);
        let out_path = shard_dir.join(format!("{eid}.md"));
        fs::write(&out_path, md).map_err(|e| format!("write filler: {e}"))?;
        if incremental_targets.len() < 10 && seq <= 3 {
            incremental_targets.push(out_path);
        }
        written += 1;
    }
    Ok(written)
}

fn render_filler_entry(kb: &str, eid: &str, seq: usize, rng: &mut Rng) -> String {
    let etype = match kb {
        "domain" => match seq % 4 {
            0 => "entity",
            1 => "procurement",
            2 => "docket",
            _ => "claim",
        },
        "timeline" => {
            if seq.is_multiple_of(2) {
                "event"
            } else {
                "filing"
            }
        }
        "research" => match seq % 3 {
            0 => "observation",
            1 => "hypothesis",
            _ => "synthesis",
        },
        _ => match seq % 3 {
            0 => "brief",
            1 => "memo",
            _ => "note",
        },
    };
    let state = rng.pick(&STATES);
    let tag1 = rng.pick(&TAGS);
    let tag2 = rng.pick(&TAGS);
    let status = rng.pick(&STATUSES);
    let year = 2021 + (rng.next_u64() % 5);
    let month = 1 + (rng.next_u64() % 12);
    let day = 1 + (rng.next_u64() % 28);
    let date = format!("{year}-{month:02}-{day:02}");
    let org = format!("{} {}", rng.pick(&ORG_ADJ), rng.pick(&ORG_NOUN));
    let subj1 = rng.pick(&SUBJECTS);
    let subj2 = rng.pick(&SUBJECTS);

    let mut fields = BTreeMap::new();
    fields.insert("status".to_owned(), json!(status));
    fields.insert("us_state".to_owned(), json!(state));
    fields.insert("date".to_owned(), json!(date));
    if kb == "domain" && seq.is_multiple_of(3) {
        fields.insert("piid".to_owned(), json!(format!("SYN-{year}-C-{seq:05}")));
    }

    let extra_para = if kb == "draft" || kb == "research" {
        format!(
            "\n\nAdditional context for {org} in {state}: periodic oversight logs confirm \
             scheduled {subj2}. Variance remained within historical tolerances across all \
             monitored quarters for record {eid}."
        )
    } else {
        String::new()
    };

    let body = format!(
        "Record {eid} documents {org} operating in {state} regarding {subj1}. \
         Staff reviewed {subj2} during {date} under standard archival procedures.{extra_para}"
    );
    let title = format!("{org} — {etype} #{seq:05} ({state})");
    let summary = format!("Synthetic {kb} {etype} covering {subj1}.");
    let mut tags = vec![tag1.to_owned()];
    if tag2 != tag1 {
        tags.push(tag2.to_owned());
    }
    create_entry_markdown(&NewEntrySpec {
        id: eid,
        title: &title,
        entry_type: etype,
        summary: Some(&summary),
        tags: &tags,
        fields: &fields,
        body: &body,
    })
}

fn alt_state(s: &str) -> &'static str {
    if s == "TX" {
        "OH"
    } else {
        "TX"
    }
}

fn write_library_toml(corpus_root: &Path) -> Result<(), String> {
    let toml_text = r#"library = "bench-28k"

[kbs]
domain = "domain"
timeline = "timeline"
research = "research"
draft = "draft"
"#;
    fs::write(corpus_root.join(".fes2-library.toml"), toml_text)
        .map_err(|e| format!("write .fes2-library.toml: {e}"))
}

const KB_YAML_SPECS: [(&str, &str); 4] = [
    (
        "domain",
        r#"version: 2
name: domain
description: "Synthetic domain KB (entities, procurements, dockets, claims)"
types:
  entity:
    default_path: "entries/{id}.md"
    enforce_path: false
    fields:
      status: { type: text }
      us_state: { type: text }
      date: { type: date }
  procurement:
    default_path: "entries/{id}.md"
    enforce_path: false
    fields:
      status: { type: text }
      us_state: { type: text }
      date: { type: date }
      piid: { type: text }
  docket:
    default_path: "entries/{id}.md"
    enforce_path: false
    fields:
      status: { type: text }
      us_state: { type: text }
      date: { type: date }
  claim:
    default_path: "entries/{id}.md"
    enforce_path: false
    fields:
      status: { type: text }
      us_state: { type: text }
      date: { type: date }
"#,
    ),
    (
        "timeline",
        r#"version: 2
name: timeline
description: "Synthetic timeline KB (events, filings)"
types:
  event:
    default_path: "entries/{id}.md"
    enforce_path: false
    fields:
      status: { type: text }
      us_state: { type: text }
      date: { type: date }
  filing:
    default_path: "entries/{id}.md"
    enforce_path: false
    fields:
      status: { type: text }
      us_state: { type: text }
      date: { type: date }
"#,
    ),
    (
        "research",
        r#"version: 2
name: research
description: "Synthetic research KB (observations, hypotheses, syntheses)"
types:
  observation:
    default_path: "entries/{id}.md"
    enforce_path: false
    fields:
      status: { type: text }
      us_state: { type: text }
      date: { type: date }
  hypothesis:
    default_path: "entries/{id}.md"
    enforce_path: false
    fields:
      status: { type: text }
      us_state: { type: text }
      date: { type: date }
  synthesis:
    default_path: "entries/{id}.md"
    enforce_path: false
    fields:
      status: { type: text }
      us_state: { type: text }
      date: { type: date }
"#,
    ),
    (
        "draft",
        r#"version: 2
name: draft
description: "Synthetic draft KB (briefs, memos, notes)"
types:
  brief:
    default_path: "entries/{id}.md"
    enforce_path: false
    fields:
      status: { type: text }
      us_state: { type: text }
      date: { type: date }
  memo:
    default_path: "entries/{id}.md"
    enforce_path: false
    fields:
      status: { type: text }
      us_state: { type: text }
      date: { type: date }
  note:
    default_path: "entries/{id}.md"
    enforce_path: false
    fields:
      status: { type: text }
      us_state: { type: text }
      date: { type: date }
"#,
    ),
];

fn write_kb_yamls(corpus_root: &Path) -> Result<(), String> {
    for (kb, yaml) in KB_YAML_SPECS {
        let dir = corpus_root.join(kb);
        fs::create_dir_all(&dir).map_err(|e| format!("mkdir kb: {e}"))?;
        fs::write(dir.join("kb.yaml"), yaml).map_err(|e| format!("write kb.yaml: {e}"))?;
    }
    Ok(())
}
