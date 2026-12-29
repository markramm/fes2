//! A copy of the mirrored suite to edit, and a tool in this process that answers from it.

pub mod programs;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use fes2_conformance::{
    run, Adapter, AdapterError, Json, KbCopy, KnownGaps, Level, Object, Options, Report, Suite,
    Verdict,
};
use tempfile::TempDir;

/// The suite mirrored from Pyrite.
pub fn mirror() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/conformance/pyrite")
}

/// A copy of the suite that a test may edit.
pub struct SuiteCopy(TempDir);

impl SuiteCopy {
    pub fn new() -> Self {
        let dir = TempDir::new().expect("a temporary folder");
        copy(&mirror(), dir.path());
        Self(dir)
    }

    pub fn path(&self) -> &Path {
        self.0.path()
    }

    pub fn write(&self, path: &str, text: &str) {
        fs::write(self.path().join(path), text).expect(path);
    }

    /// Change a JSON file of the suite.
    pub fn edit(&self, path: &str, edit: impl FnOnce(&mut Json)) {
        let mut data = read_json(&self.path().join(path));
        edit(&mut data);
        self.write(path, &data.to_string());
    }

    pub fn grade(&self, tool: &dyn Adapter, options: &Options) -> Report {
        let suite = Suite::load(self.path()).expect("the suite loads");
        run(&suite, tool, options).expect("the run starts")
    }
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("a folder");
    for entry in fs::read_dir(from).expect("a folder of the suite") {
        let entry = entry.expect("an entry");
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).expect("a copy");
        }
    }
}

pub fn read_json(path: &Path) -> Json {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    Json::parse(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The value at `path` in `data`: a member by name, an item by number.
pub fn at<'a>(data: &'a mut Json, path: &[&str]) -> &'a mut Json {
    path.iter().fold(data, |value, key| match value {
        Json::Object(members) => members.entry((*key).to_owned()).or_insert(Json::Null),
        Json::Array(items) => &mut items[key.parse::<usize>().expect("an index")],
        other => panic!("{key}: nothing inside {other}"),
    })
}

pub fn push(list: &mut Json, item: Json) {
    match list {
        Json::Array(items) => items.push(item),
        other => panic!("not a list: {other}"),
    }
}

/// The item of a manifest's `entries` with this path.
pub fn entry<'a>(manifest: &'a mut Json, path: &str) -> &'a mut Json {
    let Json::Array(entries) = at(manifest, &["entries"]) else {
        panic!("no entries");
    };
    let is_it = |e: &&mut Json| e.as_object().and_then(|e| e["path"].as_str()) == Some(path);
    entries.iter_mut().find(is_it).expect(path)
}

pub fn json(text: &str) -> Json {
    Json::parse(text).expect(text)
}

/// One question to the tool.
pub struct Question<'a> {
    pub name: &'static str,
    pub kb: &'a KbCopy,
    pub path: &'a str,
}

impl Question<'_> {
    /// Whether this copy of the KB still has its `.kb/meta/`.
    pub fn has_meta(&self) -> bool {
        self.kb.dir().join(".kb/meta").is_dir()
    }
}

type Tweak = Box<dyn Fn(&Question, &mut Json) + Sync>;

/// A tool that answers from the expected files, as Pyrite's stub adapter does, with every answer
/// passed through a change of the test's choice.
pub struct Tool {
    truth: PathBuf,
    tweak: Tweak,
}

impl Tool {
    /// A tool that is always right.
    pub fn right() -> Self {
        Self::wrong(|_, _| {})
    }

    /// A tool that is right but for `tweak`.
    pub fn wrong(tweak: impl Fn(&Question, &mut Json) + Sync + 'static) -> Self {
        Self {
            truth: mirror(),
            tweak: Box::new(tweak),
        }
    }

    /// Answer from this suite's expected files instead of the mirror's.
    pub fn answering_from(mut self, truth: &SuiteCopy) -> Self {
        self.truth = truth.path().to_owned();
        self
    }

    fn finish(&self, question: &Question, mut answer: Json) -> Result<Object, AdapterError> {
        (self.tweak)(question, &mut answer);
        match answer {
            Json::Object(answer) => Ok(answer),
            other => Err(AdapterError::new(format!("the tool broke: {other}"))),
        }
    }

    fn expected(&self, kb: &KbCopy, file: &str) -> PathBuf {
        self.truth.join("expected").join(kb.fixture()).join(file)
    }

    /// The refused files that this copy holds, with the answer to each.
    fn refusals(&self, kb: &KbCopy) -> Object {
        let file = self.expected(kb, "pin/refusals.json");
        if !file.is_file() {
            return Object::new();
        }
        let cases = read_json(&file).as_object().cloned().expect("cases");
        cases
            .into_iter()
            .filter(|(path, _)| kb.dir().join(path).is_file())
            .map(|(path, mut case)| (path, at(&mut case, &["expected"]).clone()))
            .collect()
    }
}

impl Adapter for Tool {
    fn list(&self, kb: &KbCopy) -> Result<Object, AdapterError> {
        let mut paths: Vec<Json> = self.refusals(kb).into_keys().map(Json::from).collect();
        let manifest = read_json(&self.expected(kb, "read.json"));
        for entry in manifest.as_object().expect("a manifest")["entries"]
            .as_array()
            .expect("entries")
        {
            paths.push(entry.as_object().expect("an entry")["path"].clone());
        }
        let answer = Object::from([("paths".to_owned(), paths.into())]);
        let (name, path) = ("list", "");
        self.finish(&Question { name, kb, path }, answer.into())
    }

    fn read(&self, kb: &KbCopy, path: &str) -> Result<Object, AdapterError> {
        let name = "read";
        let question = Question { name, kb, path };
        if let Some(vector) = kb.fixture().strip_prefix("rebuild/") {
            let file = self.truth.join(format!("meta/rebuild/{vector}.json"));
            let meta = at(&mut read_json(&file), &["expected"]).clone();
            return self.finish(&question, Object::from([("meta".to_owned(), meta)]).into());
        }
        if let Some(refusal) = self.refusals(kb).remove(path) {
            return self.finish(&question, refusal);
        }
        let mut manifest = read_json(&self.expected(kb, "read.json"));
        let mut answer = entry(&mut manifest, path).clone();
        if let Json::Object(answer) = &mut answer {
            let deleted = answer.remove("meta_deleted");
            if let Some(deleted) = deleted.filter(|_| !question.has_meta()) {
                answer.insert("meta".to_owned(), deleted);
            }
        }
        let golden = fs::read(self.expected(kb, "pin").join(path));
        if golden.is_ok_and(|golden| fs::read(kb.dir().join(path)).ok() == Some(golden)) {
            let id = at(&mut answer, &["id"]).clone();
            *at(&mut answer, &["frontmatter", "id"]) = id;
        }
        self.finish(&question, answer)
    }

    fn declarations(&self, kb: &KbCopy) -> Result<Object, AdapterError> {
        let mut manifest = read_json(&self.expected(kb, "declarations.json"));
        if let Json::Array(declarations) = at(&mut manifest, &["declarations"]) {
            for declaration in declarations {
                let expected = at(declaration, &["expected"]).clone();
                *at(declaration, &["answer"]) = expected;
            }
        }
        let mut lists = read_json(&self.truth.join("meta-lists.json"));
        let types = at(&mut manifest, &["defaults_types"]).clone();
        for name in types.as_array().unwrap_or_default() {
            let name = name.as_str().expect("a type");
            let mut names = at(&mut lists, &["defaults", "every_type"]).clone();
            let own = at(&mut lists, &["defaults", "types", name]).clone();
            for field in own.as_array().unwrap_or_default() {
                push(&mut names, field.clone());
            }
            let defaults = at(&mut manifest, &["defaults"]);
            if *defaults == Json::Null {
                *defaults = Object::new().into();
            }
            *at(defaults, &[name]) = names;
        }
        let (name, path) = ("declarations", "");
        self.finish(&Question { name, kb, path }, manifest)
    }

    fn pin(&self, kb: &KbCopy) -> Result<Object, AdapterError> {
        let goldens = self.expected(kb, "pin");
        if goldens.is_dir() {
            copy(&goldens, kb.dir());
            fs::remove_file(kb.dir().join("refusals.json")).expect("only the goldens stay");
        }
        let (name, path) = ("pin", "");
        self.finish(&Question { name, kb, path }, self.refusals(kb).into())
    }
}

/// Grade one fixture at `level`, with these known gaps.
pub fn only(fixture: &str, level: Level, gaps: &str) -> Options {
    Options {
        fixtures: vec![fixture.to_owned()],
        ..all(level, gaps)
    }
}

/// Grade every fixture at `level`, without the slow part of a full run, the `rebuild/` values.
pub fn fixtures(level: Level) -> Options {
    let names = ["defaults", "hand-written", "typed"];
    Options {
        fixtures: names.map(str::to_owned).into(),
        ..all(level, "")
    }
}

/// Grade everything at `level`, with these known gaps.
pub fn all(level: Level, gaps: &str) -> Options {
    Options {
        known_gaps: KnownGaps::parse(gaps).expect("a known-gaps list"),
        ..Options::new(level)
    }
}

pub fn names(report: &Report, verdict: Verdict) -> BTreeSet<&str> {
    report
        .with(verdict)
        .map(|case| case.name.as_str())
        .collect()
}

/// Check that exactly `cases` failed, and return why the first one did.
#[track_caller]
pub fn assert_failed(report: &Report, cases: &[&str]) -> String {
    let failed: Vec<_> = report.with(Verdict::Fail).collect();
    let wanted: BTreeSet<_> = cases.iter().copied().collect();
    assert_eq!(names(report, Verdict::Fail), wanted, "{failed:#?}");
    assert_eq!(report.is_success(), cases.is_empty());
    let first = failed.first().and_then(|case| case.reason.clone());
    first.unwrap_or_default()
}
