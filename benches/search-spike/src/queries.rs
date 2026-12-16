use crate::metrics::QueryCategory;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalFilterSpec {
    pub kbs: Vec<String>,
    pub entry_types: Vec<String>,
    pub tags: Vec<String>,
    pub where_pairs: Vec<(String, String)>,
    pub since: Option<String>,
    pub until: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalQuery {
    pub id: String,
    pub category: QueryCategory,
    pub text: String,
    pub filters: EvalFilterSpec,
    pub qrels: BTreeMap<String, u8>,
    pub deep_passage: bool,
}

#[derive(Debug, Clone)]
pub struct TopicSpec {
    pub query_id: &'static str,
    pub category: QueryCategory,
    pub query_text: &'static str,
    pub kb: &'static str,
    pub entry_type: &'static str,
    pub us_state: &'static str,
    pub status: &'static str,
    pub date: &'static str,
    pub tag: &'static str,
    pub primary_title: &'static str,
    pub primary_body: &'static str,
    pub secondary_title: &'static str,
    pub secondary_body: &'static str,
    pub distractor_body: Option<&'static str>,
    pub deep_passage: bool,
    pub filter_kb: bool,
    pub filter_type: bool,
    pub filter_tag: bool,
    pub filter_state: bool,
    pub filter_since: Option<&'static str>,
    pub filter_until: Option<&'static str>,
}

pub fn positive_topic_specs() -> Vec<TopicSpec> {
    let mut specs = Vec::with_capacity(45);
    specs.extend(exact_id_specs());
    specs.extend(crate::queries_invest::multi_facet_specs());
    specs.extend(crate::queries_invest::paraphrase_specs());
    specs
}

pub fn true_negative_queries() -> Vec<EvalQuery> {
    let items: [(&str, &str); 15] = [
        ("Q46", "tokamak magnetic plasma divertor"),
        ("Q47", "paleolithic obsidian flint knapping"),
        ("Q48", "byzantine liturgical polyphony manuscript"),
        ("Q49", "exoplanet atmospheric methane spectroscopy"),
        ("Q50", "superconducting josephson junction qubit"),
        ("Q51", "cambrian trilobite fossil stratigraphy"),
        ("Q52", "venetian murano glassblowing annealing"),
        ("Q53", "hadron calorimeter scintillator calibration"),
        ("Q54", "siberian permafrost mammoth ivory"),
        ("Q55", "kestrel falconry hood leatherwork"),
        // Partial-overlap trap queries (word 1 absent, word 2 common in corpus)
        ("Q56", "quasar conduit"),
        ("Q57", "xenon procurement"),
        ("Q58", "astrolabe docket"),
        ("Q59", "krypton telemetry"),
        ("Q60", "trilobite bond"),
    ];
    items
        .into_iter()
        .map(|(id, text)| EvalQuery {
            id: id.to_owned(),
            category: QueryCategory::TrueNegative,
            text: text.to_owned(),
            filters: EvalFilterSpec {
                kbs: Vec::new(),
                entry_types: Vec::new(),
                tags: Vec::new(),
                where_pairs: Vec::new(),
                since: None,
                until: None,
            },
            qrels: BTreeMap::new(),
            deep_passage: false,
        })
        .collect()
}

fn exact_id_specs() -> Vec<TopicSpec> {
    let mut specs = exact_id_specs_part1();
    specs.extend(exact_id_specs_part2());
    specs.extend(exact_id_specs_part3());
    specs
}

fn exact_id_specs_part1() -> Vec<TopicSpec> {
    vec![
        TopicSpec {
            query_id: "Q01", category: QueryCategory::ExactId, query_text: "FA8650-24-C-4109",
            kb: "domain", entry_type: "procurement", us_state: "OH", status: "open", date: "2024-06-14", tag: "procurement",
            primary_title: "Award record FA8650-24-C-4109 to Meridian Systems",
            primary_body: "Contract FA8650-24-C-4109 covers acoustic bridge telemetry sensors across district corridors.",
            secondary_title: "Amendment log for FA8650-24-C-4109",
            secondary_body: "Supplemental delivery schedule modifying PIID FA8650-24-C-4109 unit counts.",
            distractor_body: None, deep_passage: false,
            filter_kb: false, filter_type: false, filter_tag: false, filter_state: false, filter_since: None, filter_until: None,
        },
        TopicSpec {
            query_id: "Q02", category: QueryCategory::ExactId, query_text: "W912HQ-25-P-0883",
            kb: "domain", entry_type: "procurement", us_state: "VA", status: "verified", date: "2025-02-19", tag: "water",
            primary_title: "Task order W912HQ-25-P-0883 culvert inspection",
            primary_body: "Engineering firm selected under W912HQ-25-P-0883 for estuary floodgate modeling.",
            secondary_title: "Closeout memo W912HQ-25-P-0883",
            secondary_body: "Final invoice verification referencing contract W912HQ-25-P-0883.",
            distractor_body: None, deep_passage: false,
            filter_kb: false, filter_type: false, filter_tag: false, filter_state: false, filter_since: None, filter_until: None,
        },
        TopicSpec {
            query_id: "Q03", category: QueryCategory::ExactId, query_text: "GS-35F-0491X",
            kb: "domain", entry_type: "procurement", us_state: "TX", status: "open", date: "2024-11-03", tag: "telemetry",
            primary_title: "Schedule contract GS-35F-0491X fleet software",
            primary_body: "Master schedule GS-35F-0491X supplies transit dispatch analytics licenses.",
            secondary_title: "Price list review GS-35F-0491X",
            secondary_body: "Annual labor rate check under GSA schedule GS-35F-0491X.",
            distractor_body: None, deep_passage: false,
            filter_kb: false, filter_type: false, filter_tag: false, filter_state: false, filter_since: None, filter_until: None,
        },
        TopicSpec {
            query_id: "Q04", category: QueryCategory::ExactId, query_text: "84-3910427",
            kb: "domain", entry_type: "entity", us_state: "AZ", status: "verified", date: "2024-04-21", tag: "governance",
            primary_title: "Meridian Conduit Authority profile",
            primary_body: "Registered issuer EIN 84-3910427 operating regional water conduit financing.",
            secondary_title: "Form 990 summary for EIN 84-3910427",
            secondary_body: "Annual tax filing under EIN 84-3910427 reporting trustee fees.",
            distractor_body: None, deep_passage: false,
            filter_kb: false, filter_type: false, filter_tag: false, filter_state: false, filter_since: None, filter_until: None,
        },
        TopicSpec {
            query_id: "Q05", category: QueryCategory::ExactId, query_text: "47-2189654",
            kb: "domain", entry_type: "entity", us_state: "PA", status: "open", date: "2025-01-12", tag: "bond",
            primary_title: "Keystone Municipal Advisors LLC",
            primary_body: "Financial advisory entity EIN 47-2189654 registered in municipal bond filings.",
            secondary_title: "Disclosure attachment 47-2189654",
            secondary_body: "Conflict screening record referencing tax ID 47-2189654.",
            distractor_body: None, deep_passage: false,
            filter_kb: false, filter_type: false, filter_tag: false, filter_state: false, filter_since: None, filter_until: None,
        },
        TopicSpec {
            query_id: "Q06", category: QueryCategory::ExactId, query_text: "DKT-2025-0418",
            kb: "domain", entry_type: "docket", us_state: "MI", status: "open", date: "2025-05-08", tag: "docket",
            primary_title: "Administrative proceeding DKT-2025-0418",
            primary_body: "Hearing notice in docket DKT-2025-0418 regarding Great Lakes shoreline permit.",
            secondary_title: "Exhibit index for DKT-2025-0418",
            secondary_body: "Evidentiary binder filed under proceeding DKT-2025-0418.",
            distractor_body: None, deep_passage: false,
            filter_kb: false, filter_type: false, filter_tag: false, filter_state: false, filter_since: None, filter_until: None,
        },
        TopicSpec {
            query_id: "Q07", category: QueryCategory::ExactId, query_text: "DKT-2024-7731",
            kb: "timeline", entry_type: "filing", us_state: "CO", status: "verified", date: "2024-09-22", tag: "permit",
            primary_title: "Motion to compel in DKT-2024-7731",
            primary_body: "Timeline entry recording motion submission under docket DKT-2024-7731.",
            secondary_title: "Scheduling order DKT-2024-7731",
            secondary_body: "Magistrate deadline extension entered in DKT-2024-7731.",
            distractor_body: None, deep_passage: false,
            filter_kb: false, filter_type: false, filter_tag: false, filter_state: false, filter_since: None, filter_until: None,
        },
    ]
}

fn exact_id_specs_part2() -> Vec<TopicSpec> {
    vec![
        TopicSpec {
            query_id: "Q08",
            category: QueryCategory::ExactId,
            query_text: "287(g)",
            kb: "research",
            entry_type: "observation",
            us_state: "NC",
            status: "verified",
            date: "2025-03-11",
            tag: "governance",
            primary_title: "County 287(g) memorandum analysis",
            primary_body:
                "Review of 287(g) detention task-force agreements and automated plate queries.",
            secondary_title: "Addendum on 287(g) renewal clauses",
            secondary_body:
                "Cross-check of 287(g) reporting obligations across three rural counties.",
            distractor_body: None,
            deep_passage: false,
            filter_kb: false,
            filter_type: false,
            filter_tag: false,
            filter_state: false,
            filter_since: None,
            filter_until: None,
        },
        TopicSpec {
            query_id: "Q09",
            category: QueryCategory::ExactId,
            query_text: "CFR-48.52.219",
            kb: "research",
            entry_type: "claim",
            us_state: "WA",
            status: "supported",
            date: "2024-08-04",
            tag: "procurement",
            primary_title: "Subcontracting compliance under CFR-48.52.219",
            primary_body:
                "Claim testing small-business subcontracting plan thresholds in CFR-48.52.219.",
            secondary_title: "Audit footnote CFR-48.52.219",
            secondary_body: "Inspector guidance citing clause CFR-48.52.219 compliance metrics.",
            distractor_body: None,
            deep_passage: false,
            filter_kb: false,
            filter_type: false,
            filter_tag: false,
            filter_state: false,
            filter_since: None,
            filter_until: None,
        },
        TopicSpec {
            query_id: "Q10",
            category: QueryCategory::ExactId,
            query_text: "IRC-103(b)(4)",
            kb: "draft",
            entry_type: "memo",
            us_state: "TX",
            status: "draft",
            date: "2025-07-02",
            tag: "bond",
            primary_title: "Tax-exempt authority under IRC-103(b)(4)",
            primary_body:
                "Draft legal memo analyzing private-activity conduit exemption IRC-103(b)(4).",
            secondary_title: "Brief excerpt citing IRC-103(b)(4)",
            secondary_body: "Summary paragraph comparing IRC-103(b)(4) industrial bond caps.",
            distractor_body: None,
            deep_passage: false,
            filter_kb: false,
            filter_type: false,
            filter_tag: false,
            filter_state: false,
            filter_since: None,
            filter_until: None,
        },
        TopicSpec {
            query_id: "Q11",
            category: QueryCategory::ExactId,
            query_text: "NLETS-7741-B",
            kb: "timeline",
            entry_type: "event",
            us_state: "GA",
            status: "open",
            date: "2025-04-17",
            tag: "telemetry",
            primary_title: "Audit trigger NLETS-7741-B",
            primary_body:
                "Interstate terminal log NLETS-7741-B flagged an unattributed batch lookup.",
            secondary_title: "Follow-up response NLETS-7741-B",
            secondary_body: "Agency compliance officer acknowledged alert NLETS-7741-B.",
            distractor_body: None,
            deep_passage: false,
            filter_kb: false,
            filter_type: false,
            filter_tag: false,
            filter_state: false,
            filter_since: None,
            filter_until: None,
        },
    ]
}

fn exact_id_specs_part3() -> Vec<TopicSpec> {
    vec![
        TopicSpec {
            query_id: "Q12",
            category: QueryCategory::ExactId,
            query_text: "EPA-R04-2025-019",
            kb: "domain",
            entry_type: "docket",
            us_state: "GA",
            status: "contested",
            date: "2025-06-30",
            tag: "water",
            primary_title: "Discharge permit challenge EPA-R04-2025-019",
            primary_body:
                "Administrative appeal EPA-R04-2025-019 contesting industrial stormwater limits.",
            secondary_title: "Sampling appendix EPA-R04-2025-019",
            secondary_body: "Upstream turbidity measurements submitted in EPA-R04-2025-019.",
            distractor_body: None,
            deep_passage: false,
            filter_kb: false,
            filter_type: false,
            filter_tag: false,
            filter_state: false,
            filter_since: None,
            filter_until: None,
        },
        TopicSpec {
            query_id: "Q13",
            category: QueryCategory::ExactId,
            query_text: "UEI-M9K4P7L2X8Q1",
            kb: "domain",
            entry_type: "entity",
            us_state: "MN",
            status: "verified",
            date: "2024-12-05",
            tag: "procurement",
            primary_title: "Northstar Civic Transit UEI-M9K4P7L2X8Q1",
            primary_body:
                "Unique entity identifier UEI-M9K4P7L2X8Q1 verified against federal SAM extract.",
            secondary_title: "Vendor ownership note UEI-M9K4P7L2X8Q1",
            secondary_body: "Parent holding disclosure linked to UEI-M9K4P7L2X8Q1.",
            distractor_body: None,
            deep_passage: false,
            filter_kb: false,
            filter_type: false,
            filter_tag: false,
            filter_state: false,
            filter_since: None,
            filter_until: None,
        },
        TopicSpec {
            query_id: "Q14",
            category: QueryCategory::ExactId,
            query_text: "FERC-EL25-094",
            kb: "timeline",
            entry_type: "filing",
            us_state: "OR",
            status: "open",
            date: "2025-08-14",
            tag: "energy",
            primary_title: "Interconnection tariff dispute FERC-EL25-094",
            primary_body:
                "Utility complaint FERC-EL25-094 challenging transmission curtailment allocation.",
            secondary_title: "Intervenor brief FERC-EL25-094",
            secondary_body: "Municipal power cooperative comments entered in FERC-EL25-094.",
            distractor_body: None,
            deep_passage: false,
            filter_kb: false,
            filter_type: false,
            filter_tag: false,
            filter_state: false,
            filter_since: None,
            filter_until: None,
        },
        TopicSpec {
            query_id: "Q15",
            category: QueryCategory::ExactId,
            query_text: "SEC-34-99104",
            kb: "draft",
            entry_type: "brief",
            us_state: "PA",
            status: "review",
            date: "2025-09-09",
            tag: "audit",
            primary_title: "Enforcement release SEC-34-99104 summary",
            primary_body:
                "Draft briefing summarizing municipal underwriter settlement SEC-34-99104.",
            secondary_title: "Footnote table SEC-34-99104",
            secondary_body: "Disgorgement figures reconciled against order SEC-34-99104.",
            distractor_body: None,
            deep_passage: false,
            filter_kb: false,
            filter_type: false,
            filter_tag: false,
            filter_state: false,
            filter_since: None,
            filter_until: None,
        },
    ]
}
