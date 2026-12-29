//! What a run found, and what a known gap may excuse.

use std::collections::BTreeSet;

use crate::compare::Graded;
use crate::gaps::KnownGaps;
use crate::json::{Json, Object};
use crate::run::Level;

/// The classes of vectors under `meta/`.
const VECTOR_CLASSES: [&str; 6] = [
    "hash/",
    "filename/",
    "parse/",
    "rebuild/",
    "convert/",
    "inline/",
];

/// The verdict on one case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Verdict {
    /// The answer is right.
    Pass,
    /// The answer is wrong, and the case is a known gap.
    Gap,
    /// The answer is wrong; or it is right, but the case is still on the known-gaps list.
    Fail,
}

impl Verdict {
    /// `PASS`, `GAP` or `FAIL`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Gap => "GAP",
            Self::Fail => "FAIL",
        }
    }
}

/// One graded case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaseResult {
    /// The case's name, such as `typed/notes/river-survey.md:id`.
    pub name: String,
    /// The verdict.
    pub verdict: Verdict,
    /// Why it did not pass. The wording is for people and may change.
    pub reason: Option<String>,
}

/// The result of a run.
#[derive(Debug, Clone)]
pub struct Report {
    pub(crate) level: Level,
    pub(crate) fixtures: Vec<String>,
    pub(crate) cases: Vec<CaseResult>,
}

impl Report {
    /// The level that was graded.
    #[must_use]
    pub fn level(&self) -> Level {
        self.level
    }

    /// The fixtures that were graded.
    #[must_use]
    pub fn fixtures(&self) -> &[String] {
        &self.fixtures
    }

    /// Every case, in the order it was graded.
    #[must_use]
    pub fn cases(&self) -> &[CaseResult] {
        &self.cases
    }

    /// How many cases have this verdict.
    #[must_use]
    pub fn count(&self, verdict: Verdict) -> usize {
        self.with(verdict).count()
    }

    /// The cases with this verdict.
    pub fn with(&self, verdict: Verdict) -> impl Iterator<Item = &CaseResult> {
        self.cases.iter().filter(move |c| c.verdict == verdict)
    }

    /// Whether no case failed. Known gaps do not count as failures.
    #[must_use]
    pub fn is_success(&self) -> bool {
        self.count(Verdict::Fail) == 0
    }

    /// The report as JSON: `level`, `fixtures`, `passed`, `gaps`, `failed` and `cases`, each case
    /// with `name`, `verdict` (`pass`, `gap` or `fail`) and, when there is one, `reason`.
    #[must_use]
    pub fn to_json(&self) -> Json {
        let count = |v| Json::Int(self.count(v).to_string());
        let case = |case: &CaseResult| {
            let verdict = case.verdict.as_str().to_ascii_lowercase();
            let mut members = Object::from([
                ("name".to_owned(), case.name.clone().into()),
                ("verdict".to_owned(), verdict.into()),
            ]);
            if let Some(reason) = &case.reason {
                members.insert("reason".to_owned(), reason.clone().into());
            }
            Json::Object(members)
        };
        let fixtures: Vec<Json> = self.fixtures.iter().cloned().map(Json::from).collect();
        let cases: Vec<Json> = self.cases.iter().map(case).collect();
        Json::Object(Object::from([
            ("level".to_owned(), self.level.as_str().into()),
            ("fixtures".to_owned(), fixtures.into()),
            ("passed".to_owned(), count(Verdict::Pass)),
            ("gaps".to_owned(), count(Verdict::Gap)),
            ("failed".to_owned(), count(Verdict::Fail)),
            ("cases".to_owned(), cases.into()),
        ]))
    }
}

/// Turn graded cases into verdicts. `vectors` says whether the vectors were part of the run.
pub(crate) fn report(
    graded: Vec<Graded>,
    level: Level,
    fixtures: Vec<String>,
    gaps: &KnownGaps,
    vectors: bool,
) -> Report {
    let seen: BTreeSet<_> = graded.iter().map(|g| g.case.clone()).collect();
    let mut cases: Vec<_> = graded.into_iter().map(|g| judge(g, gaps)).collect();
    let in_scope = |case: &str| {
        let fixture = |name: &String| case.strip_prefix(name.as_str())?.strip_prefix('/');
        let ran = fixtures.iter().any(|name| fixture(name).is_some());
        let pin = is_pin_case(case) && level == Level::L0;
        !pin && (ran || vectors && is_vector_case(case))
    };
    for (case, issue) in gaps.iter() {
        if !seen.contains(case) && in_scope(case) {
            let why = format!("on the known-gaps list ({issue}) but no such case: remove the line");
            cases.push(CaseResult {
                name: case.to_owned(),
                verdict: Verdict::Fail,
                reason: Some(why),
            });
        }
    }
    Report {
        level,
        fixtures,
        cases,
    }
}

fn judge(graded: Graded, gaps: &KnownGaps) -> CaseResult {
    let issue = gaps.issue(&graded.case);
    let (verdict, reason) = match (graded.problem, issue) {
        (None, None) => (Verdict::Pass, None),
        (None, Some(issue)) => {
            let why = format!("passes but is on the known-gaps list ({issue}): remove the line");
            (Verdict::Fail, Some(why))
        }
        (Some(why), Some(issue)) if can_be_a_gap(&graded.case) => {
            (Verdict::Gap, Some(format!("{issue}: {why}")))
        }
        (Some(why), _) => (Verdict::Fail, Some(why)),
    };
    CaseResult {
        name: graded.case,
        verdict,
        reason,
    }
}

fn is_vector_case(case: &str) -> bool {
    VECTOR_CLASSES.iter().any(|class| case.starts_with(class))
}

fn is_pin_case(case: &str) -> bool {
    case.split_once('/')
        .is_some_and(|(_, rest)| rest.starts_with("pin/"))
}

/// No tool can be excused for a mistake in the suite, for content that depends on `.kb/meta/`, or
/// for a pin that is not the id it reads or that changes anything else.
fn can_be_a_gap(case: &str) -> bool {
    if is_pin_case(case) {
        return case.ends_with(":value");
    }
    if is_vector_case(case) {
        return case.starts_with("rebuild/") && case.ends_with(":meta");
    }
    !case.ends_with("/manifest") && !case.ends_with("/meta-deleted")
}
