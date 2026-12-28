//! A git merge driver for the append-only `.kb/meta/*.jsonl` ledgers, so that two branches that
//! both appended records merge without a conflict. It reads no KB and needs no index.
//!
//! It follows git's merge driver contract:
//! `fes meta merge-driver <base> <ours> <theirs>`
//! Writes the deduplicated union sorted by `(timestamp, id, raw_line)` to `<ours>` and exits `0`.

use chrono::{DateTime, Utc};
use serde_json::Value;
use std::path::Path;

#[derive(Debug, Clone)]
struct MergedLine {
    parsed_ts: Option<DateTime<Utc>>,
    raw_ts: String,
    id: String,
    raw_line: String,
    value: Option<Value>,
}

impl MergedLine {
    fn same_record(&self, other: &Self) -> bool {
        self.raw_line == other.raw_line || (self.value.is_some() && self.value == other.value)
    }

    fn is_in(&self, side: &[Self]) -> bool {
        side.iter().any(|l| l.same_record(self))
    }
}

fn parse_side(text: &str) -> Vec<MergedLine> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(parse_line)
        .collect()
}

fn parse_line(raw: &str) -> MergedLine {
    let mut parsed_ts = None;
    let mut raw_ts = String::new();
    let mut id = String::new();
    let value = serde_json::from_str::<Value>(raw).ok();

    if let Some(val) = &value {
        if let Some(id_str) = val
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            id = id_str.to_owned();
        }
        if let Some(ts_str) = val
            .get("ts")
            .or_else(|| val.get("timestamp"))
            .or_else(|| val.get("created_at"))
            .and_then(Value::as_str)
        {
            raw_ts = ts_str.to_owned();
            parsed_ts = DateTime::parse_from_rfc3339(ts_str)
                .ok()
                .map(|dt| dt.with_timezone(&Utc));
        }
    }

    MergedLine {
        parsed_ts,
        raw_ts,
        id,
        raw_line: raw.to_owned(),
        value,
    }
}

/// Computes the deterministic, deduplicated union of three append-only `.kb/meta/*.jsonl` files.
///
/// Every distinct record is kept, so two records that happen to share an `id` both survive. The
/// exception is an edit: a `base` record gives way when one side replaced it with a new record
/// under the same `id`. Output is sorted by `(parsed_ts_utc, raw_ts, id, raw_line)` with a trailing
/// newline when non-empty.
pub(crate) fn merge_meta_jsonl(base: &str, ours: &str, theirs: &str) -> String {
    let [base, ours, theirs] = [base, ours, theirs].map(parse_side);
    let replaced_in = |line: &MergedLine, side: &[MergedLine]| {
        !line.id.is_empty()
            && !line.is_in(side)
            && side.iter().any(|l| l.id == line.id && !l.is_in(&base))
    };
    let mut entries: Vec<MergedLine> = Vec::new();
    for line in ours.iter().chain(&theirs).chain(&base) {
        let edited = line.is_in(&base) && (replaced_in(line, &ours) || replaced_in(line, &theirs));
        if !edited && !line.is_in(&entries) {
            entries.push(line.clone());
        }
    }

    entries.sort_by(|a, b| {
        // Records with valid RFC3339 timestamps sort chronologically before un-timestamped lines.
        let ts_ord = match (&a.parsed_ts, &b.parsed_ts) {
            (Some(ta), Some(tb)) => ta.cmp(tb),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        };
        ts_ord
            .then_with(|| a.raw_ts.cmp(&b.raw_ts))
            .then_with(|| a.id.cmp(&b.id))
            .then_with(|| a.raw_line.cmp(&b.raw_line))
    });

    if entries.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    for entry in entries {
        out.push_str(&entry.raw_line);
        out.push('\n');
    }
    out
}

/// Runs `fes meta merge-driver <base> <ours> <theirs>` offline, overwriting `<ours>` with the
/// merged deduplicated union and returning exit code `0` on success.
pub(crate) fn run_meta_merge_driver(base: &Path, ours: &Path, theirs: &Path) -> i32 {
    let base_text = match std::fs::read_to_string(base) {
        Ok(s) => s,
        Err(err) => {
            eprintln!(
                "error: failed to read base file '{}': {err}",
                base.display()
            );
            return 3;
        }
    };
    let ours_text = match std::fs::read_to_string(ours) {
        Ok(s) => s,
        Err(err) => {
            eprintln!(
                "error: failed to read ours file '{}': {err}",
                ours.display()
            );
            return 3;
        }
    };
    let theirs_text = match std::fs::read_to_string(theirs) {
        Ok(s) => s,
        Err(err) => {
            eprintln!(
                "error: failed to read theirs file '{}': {err}",
                theirs.display()
            );
            return 3;
        }
    };

    let merged = merge_meta_jsonl(&base_text, &ours_text, &theirs_text);
    if let Err(err) = std::fs::write(ours, merged.as_bytes()) {
        eprintln!(
            "error: failed to write merged output to '{}': {err}",
            ours.display()
        );
        return 3;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_deduplicates_and_sorts_by_timestamp_and_id() {
        let base = r#"{"id":"m-1","ts":"2026-01-01T10:00:00Z","kind":"work_log","note":"base"}"#;
        let ours = concat!(
            r#"{"id":"m-1","ts":"2026-01-01T10:00:00Z","kind":"work_log","note":"base"}"#,
            "\n",
            r#"{"id":"m-3","ts":"2026-01-01T12:00:00Z","kind":"review","note":"ours"}"#,
            "\n"
        );
        let theirs = concat!(
            r#"{"id":"m-1","ts":"2026-01-01T10:00:00Z","kind":"work_log","note":"base"}"#,
            "\n",
            r#"{"id":"m-2","ts":"2026-01-01T11:00:00+00:00","kind":"verification","note":"theirs"}"#,
            "\n",
            r#"{"id":"m-3","ts":"2026-01-01T12:00:00Z","kind":"review","note":"theirs-dup"}"#,
            "\n"
        );

        let merged = merge_meta_jsonl(base, ours, theirs);
        let lines: Vec<&str> = merged.lines().collect();
        assert_eq!(lines.len(), 4);
        assert!(lines[0].contains("\"m-1\""));
        assert!(lines[1].contains("\"m-2\""));
        // Different records that share an id are both kept, and stay kept on the next merge.
        assert!(lines[2].contains("\"m-3\"") && lines[2].contains("\"ours\""));
        assert!(lines[3].contains("\"m-3\"") && lines[3].contains("\"theirs-dup\""));
        assert_eq!(merge_meta_jsonl(base, &merged, theirs), merged);
        assert!(!merged.contains("<<<<<<"));
        assert!(merged.ends_with('\n'));
    }

    #[test]
    fn empty_inputs_produce_empty_output() {
        assert_eq!(merge_meta_jsonl("", "  \n\n", "\t\n"), "");
    }

    #[test]
    fn deduplicates_raw_lines_and_respects_precedence_and_tz_order() {
        let base = concat!(
            r#"{"id":"dup-id","ts":"2026-01-01T10:00:00Z","note":"from-base"}"#,
            "\n",
            "unparsed-raw-line\n",
        );
        let ours = r#"{"id":"tz-late","created_at":"2026-01-01T13:00:00+02:00","note":"11:00Z"}"#;
        let theirs = concat!(
            r#"{"id":"dup-id","ts":"2026-01-01T10:00:00Z","note":"from-theirs"}"#,
            "\n",
            r#"{"id":"tz-early","timestamp":"2026-01-01T05:30:00-05:00","note":"10:30Z"}"#,
            "\n",
            "unparsed-raw-line\n",
        );

        let merged = merge_meta_jsonl(base, ours, theirs);
        let lines: Vec<&str> = merged.lines().collect();
        assert_eq!(lines.len(), 4);
        assert!(lines[0].contains("\"dup-id\"") && lines[0].contains("\"from-theirs\""));
        assert!(lines[1].contains("\"tz-early\""));
        assert!(lines[2].contains("\"tz-late\""));
        assert_eq!(lines[3], "unparsed-raw-line");
    }

    #[test]
    fn run_meta_merge_driver_overwrites_ours_and_handles_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("base.jsonl");
        let ours = dir.path().join("ours.jsonl");
        let theirs = dir.path().join("theirs.jsonl");

        std::fs::write(&base, "{\"id\":\"m-1\",\"ts\":\"2026-01-01T00:00:01Z\"}\n").unwrap();
        std::fs::write(
            &ours,
            "{\"id\":\"m-1\",\"ts\":\"2026-01-01T00:00:01Z\"}\n{\"id\":\"m-2\",\"ts\":\"2026-01-01T00:00:02Z\"}\n",
        )
        .unwrap();
        std::fs::write(
            &theirs,
            "{\"id\":\"m-1\",\"ts\":\"2026-01-01T00:00:01Z\"}\n{\"id\":\"m-3\",\"ts\":\"2026-01-01T00:00:03Z\"}\n",
        )
        .unwrap();

        assert_eq!(run_meta_merge_driver(&base, &ours, &theirs), 0);
        let out = std::fs::read_to_string(&ours).unwrap();
        let ids: Vec<String> = out
            .lines()
            .map(|l| {
                serde_json::from_str::<Value>(l).unwrap()["id"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(ids, vec!["m-1", "m-2", "m-3"]);

        let missing = dir.path().join("does-not-exist.jsonl");
        assert_eq!(run_meta_merge_driver(&missing, &ours, &theirs), 3);
    }
}
