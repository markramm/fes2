//! `rebuild/<vector>:meta`: the tool reads a one-entry KB built from a vector, and must rebuild
//! the same meta from its ledger.

use std::fs;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::thread;

use crate::adapter::{Adapter, KbCopy};
use crate::compare::{compare_meta, Graded};
use crate::json::{quoted, Json, Object};
use crate::ledger::ledger_name;
use crate::vectors::rebuild_vectors;
use crate::workspace::{commit_all, empty_copy};

/// Vectors read at once. Each is a KB of its own, and a tool that starts slowly would otherwise
/// take minutes over them.
const WORKERS: usize = 4;

pub(crate) fn grade(vectors: &Path, adapter: &dyn Adapter, scratch: &Path) -> Vec<Graded> {
    let vectors: Vec<_> = rebuild_vectors(vectors).into_iter().collect();
    let next = AtomicUsize::new(0);
    let graded = Mutex::new(Vec::new());
    thread::scope(|scope| {
        for _ in 0..WORKERS.min(vectors.len()) {
            scope.spawn(|| {
                while let Some((name, (input, expected))) =
                    vectors.get(next.fetch_add(1, Ordering::Relaxed))
                {
                    let problem = problem(name, input, expected, adapter, scratch);
                    let case = Graded::new(format!("rebuild/{name}:meta"), problem);
                    if let Ok(mut graded) = graded.lock() {
                        graded.push(case);
                    }
                }
            });
        }
    });
    let mut graded = graded.into_inner().unwrap_or_default();
    graded.sort_by(|a, b| a.case.cmp(&b.case));
    graded
}

fn problem(
    name: &str,
    input: &Object,
    expected: &Object,
    adapter: &dyn Adapter,
    scratch: &Path,
) -> Option<String> {
    let scratch = scratch.join("rebuild-vectors").join(name);
    let built = empty_copy(scratch, format!("rebuild/{name}"))
        .map_err(|e| e.to_string())
        .and_then(|kb| {
            let path = build(input, &kb)?;
            commit_all(&kb.dir)?;
            Ok((kb, path))
        });
    match built {
        Err(why) => Some(format!("cannot build a KB from this vector: {why}")),
        Ok((kb, path)) => match adapter.read(&kb, &path) {
            Err(error) => Some(error.to_string()),
            Ok(answer) => compare_meta(expected, answer.get("meta")),
        },
    }
}

/// Write the vector's KB and return its entry's path.
fn build(input: &Object, kb: &KbCopy) -> Result<String, String> {
    let entry = input.get("entry").and_then(Json::as_str);
    let entry = entry.ok_or("`entry` is not a string")?;
    let ledger = match input.get("ledger").filter(|ledger| ledger.is_truthy()) {
        None => "",
        Some(ledger) => ledger.as_str().ok_or("`ledger` is not a string")?,
    };
    let id = head_value(entry, "id").ok_or("its entry has no `id:` line")?;
    let entry_type = head_value(entry, "type").unwrap_or("note");
    let path = format!("entries/{}.md", id.replace('/', "-"));
    let declared = input.get("declared").unwrap_or(&Json::Null);
    let write = || -> io::Result<()> {
        fs::create_dir_all(kb.dir.join("entries"))?;
        fs::write(kb.dir.join(&path), entry)?;
        fs::write(kb.dir.join("kb.yaml"), kb_yaml(entry_type, declared))?;
        if !ledger.is_empty() {
            let meta = kb.dir.join(".kb").join("meta");
            fs::create_dir_all(&meta)?;
            fs::write(meta.join(ledger_name(id)), ledger)?;
        }
        Ok(())
    };
    write().map_err(|e| e.to_string())?;
    Ok(path)
}

/// `kb.yaml` written as JSON, which YAML reads, one member per line.
fn kb_yaml(entry_type: &str, declared: &Json) -> String {
    let declared = match declared.as_array() {
        Some(items) if !items.is_empty() => {
            let items: Vec<_> = items.iter().map(|i| format!("        {i}")).collect();
            format!("[\n{}\n      ]", items.join(",\n"))
        }
        _ => declared.to_string(),
    };
    format!(
        "{{\n  \"name\": \"rebuild\",\n  \"description\": \"A one-entry KB built from a \
         meta/rebuild/ vector (synthetic).\",\n  \"types\": {{\n    {}: {{\n      \
         \"meta_fields\": {declared}\n    }}\n  }}\n}}\n",
        quoted(entry_type)
    )
}

/// The value of the first `<key>:` line at the top level of the entry's frontmatter. This is not
/// a YAML reader: a vector's `id` and `type` are plain or quoted words.
fn head_value<'a>(entry: &'a str, key: &str) -> Option<&'a str> {
    let head = entry.split("\n---").next()?;
    let mut lines = head.split('\n');
    let value = lines.find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))?;
    let value = value.trim();
    let unquoted = ['"', '\'']
        .into_iter()
        .find_map(|quote| value.strip_prefix(quote)?.strip_suffix(quote));
    Some(unquoted.unwrap_or(value))
}
