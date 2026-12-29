# fes2-conformance

Grades any tool that reads a Markdown knowledge base against the shared KB format conformance suite, from outside: it asks the tool questions and compares the answers. It is a second reading of the rules in Pyrite's `conformance/run.py`, which stays the reference: on the same suite both must give the same verdict for every case.

It shares no code with FeS2, so that a bug in FeS2 cannot pass its own test. It reads no YAML: expected answers are JSON, and reading YAML is the job of the tool being graded.

## From the command line

```bash
fes2-conformance --suite path/to/conformance --adapter "python3 my_adapter.py" --level L0
```

An adapter is a program that answers `list <kb-dir>`, `read <kb-dir> <path>`, `declarations <kb-dir>` and, for `L0+`, `pin <kb-dir>`, each with one JSON object on standard output. Pyrite's `conformance/ADAPTER.md` specifies the answers. The options and exit codes are those of `run.py`, plus `--suite`, `--json` and `--timeout`.

## From Rust

Run a program as above with `CommandAdapter`, or implement `Adapter` to grade a library in the same process:

```rust,no_run
use fes2_conformance::{
    run, Adapter, AdapterError, Json, KbCopy, Level, Object, Options, Suite, Verdict,
};

/// A tool that takes every `.md` file in the top folder for an entry, and its text for the body.
struct MyTool;

fn failed(why: impl std::fmt::Display) -> AdapterError {
    AdapterError::new(why.to_string())
}

impl Adapter for MyTool {
    fn list(&self, kb: &KbCopy) -> Result<Object, AdapterError> {
        let mut paths: Vec<Json> = Vec::new();
        for file in std::fs::read_dir(kb.dir()).map_err(failed)? {
            let name = file.map_err(failed)?.file_name().to_string_lossy().into_owned();
            if name.ends_with(".md") {
                paths.push(name.into());
            }
        }
        Ok(Object::from([("paths".to_owned(), paths.into())]))
    }

    fn read(&self, kb: &KbCopy, path: &str) -> Result<Object, AdapterError> {
        let text = std::fs::read_to_string(kb.dir().join(path)).map_err(failed)?;
        Ok(Object::from([
            ("id".to_owned(), path.trim_end_matches(".md").into()),
            ("type".to_owned(), "note".into()),
            ("frontmatter".to_owned(), Object::new().into()),
            ("body".to_owned(), text.trim().into()),
            ("links".to_owned(), Vec::new().into()),
        ]))
    }

    fn declarations(&self, _: &KbCopy) -> Result<Object, AdapterError> {
        // An answer can also come from any JSON text.
        let answer = Json::parse(r#"{"declarations": []}"#).map_err(failed)?;
        answer.as_object().cloned().ok_or_else(|| failed("not an object"))
    }

    fn pin(&self, _: &KbCopy) -> Result<Object, AdapterError> {
        Err(failed("this tool writes no ids"))
    }
}

let suite = Suite::load("path/to/conformance")?;
let report = run(&suite, &MyTool, &Options::new(Level::L0))?;
for case in report.with(Verdict::Fail) {
    println!("{}: {}", case.name, case.reason.as_deref().unwrap_or_default());
}
assert!(report.is_success());
# Ok::<(), fes2_conformance::Error>(())
```

## Known gaps

A file with one `<case>  #<issue>` per line lists what a tool does not pass yet. A listed case that fails is a gap and does not fail the run. A listed case that passes, or that does not exist, fails it, so the list only shrinks. Some cases cannot be excused: mistakes in the suite, vectors (except `rebuild/<vector>:meta`), content that changes when `.kb/meta/` is deleted, and a pin that writes anything but the id the tool itself reads.

## Good to know

- It needs `git` on the `PATH`. Each KB is committed to a new repository in a temporary folder, and none of the user's git configuration is read.
- When an adapter call fails or runs out of time (120 seconds by default), everything it started is stopped. On Unix, a process that moved itself to a new session is out of reach. After a good answer nothing is stopped, so an adapter may keep a server running for its next call.
- Each adapter call runs in a process group of its own, so Ctrl-C in a terminal does not reach it. The program handles that itself. In a program of your own, use `CommandAdapter::stopped_by`.

## Where it differs from `run.py`

On the same suite and adapter, both give the same verdicts and exit code, but for these and the smaller ones in `kb/backlog/conformance-runner-remaining-differences.md`:

- **`run.py` stops with a traceback.** This crate goes on and reports a failed case, for example when an adapter prints bytes that are not UTF-8 on standard output or lists a path that is not a string. It exits with status 2 when a manifest cannot be used. In two cases it passes a correct answer that stops `run.py`:
  - The adapter also writes bytes that are not UTF-8 to standard error. This crate uses standard error only to explain a failed call. (When only `pin` writes them, `run.py` goes on and fails `<fixture>/pin/adapter`.)
  - An extra member, which both ignore in every answer but `pin`, holds an integer of more than 4,300 digits. That is Python's default limit.
- **An extra member named `_adapter_error`** in a `list`, `read` or `declarations` answer. `run.py` uses that name itself for a failed call, so it fails the cases that rest on the answer, except in `rebuild/`. If the value is `null`, it passes most of them instead, even when the answer is wrong. Here the member is ignored like any other extra one.
- **An adapter script without a `#!` line.** On Unix it runs here, through the shell. `run.py` cannot start it.
- **A declaration with a field name in a script that uses combining marks, such as Devanagari.** `run.py` finds it unparsable. The format allows an identifier in any script, so this crate reads it.
- **An answer nested more than 350 levels deep** is no answer here.
- **A fixture that holds `.git`, or whose `.kb` is a link,** is refused, because the run could then change files outside its copies.
- **`{"hashed": 1}` in a `filename/` vector.** The format says `true`, so here it fails.
