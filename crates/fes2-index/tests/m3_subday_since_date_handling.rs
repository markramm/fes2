#![allow(clippy::unwrap_used)]

use chrono::{TimeZone, Utc};
use fes2_index::{KbDiskSource, QueryPlanner, SqliteIndex};
use fes2_model::{render_init_kb_yaml, InitTemplate, KbSchema, QueryRequest, ReadScope};
use std::collections::BTreeMap;
use std::error::Error;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

fn write_entry_with_mtime(
    kb_dir: &Path,
    id: &str,
    fields: &BTreeMap<String, &str>,
    mtime_epoch_s: u64,
) -> TestResult {
    let mut fm = format!("---\nid: {id}\ntitle: Entry {id}\ntype: note\n");
    for (k, v) in fields {
        fm.push_str(&format!("{k}: \"{v}\"\n"));
    }
    fm.push_str("---\n\nBody text.\n");
    let path = kb_dir.join(format!("{id}.md"));
    std::fs::write(&path, fm)?;
    let file = std::fs::File::options().write(true).open(&path)?;
    file.set_modified(UNIX_EPOCH + Duration::from_secs(mtime_epoch_s))?;
    Ok(())
}

fn utc_epoch(y: i32, mo: u32, d: u32, h: u32, m: u32, s: u32) -> i64 {
    Utc.with_ymd_and_hms(y, mo, d, h, m, s)
        .single()
        .unwrap()
        .timestamp()
}

fn seed_midnight_kb(kb_dir: &Path) -> TestResult<SqliteIndex> {
    std::fs::create_dir_all(kb_dir)?;
    let kb_yaml = render_init_kb_yaml("notes", InitTemplate::Notes);
    std::fs::write(kb_dir.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;

    let old_mtime = u64::try_from(utc_epoch(2026, 12, 17, 20, 0, 0))?;
    let recent_mtime = u64::try_from(utc_epoch(2026, 12, 18, 0, 3, 0))?;

    type FixtureRow<'a> = (&'a str, &'a [(&'a str, &'a str)], u64);
    let fixtures: &[FixtureRow<'_>] = &[
        ("date-only-old", &[("date", "2026-12-18")], old_mtime),
        (
            "date-only-updated-day",
            &[("date", "2026-12-18"), ("updated", "2026-12-18")],
            old_mtime,
        ),
        (
            "date-only-recent-mtime",
            &[("date", "2026-12-18")],
            recent_mtime,
        ),
        (
            "date-only-recent-updated",
            &[("date", "2026-12-18"), ("updated", "2026-12-18T00:02:30Z")],
            old_mtime,
        ),
        (
            "date-only-recent-tz-updated",
            &[
                ("date", "2026-12-18"),
                ("updated_at", "2026-12-17T19:03:00.250-05:00"),
            ],
            old_mtime,
        ),
        ("ts-recent", &[("date", "2026-12-18T00:01:00Z")], old_mtime),
        ("ts-old", &[("date", "2026-12-17T20:00:00Z")], old_mtime),
        ("last-week", &[("date", "2026-12-12")], old_mtime),
        ("november", &[("date", "2026-11-01")], old_mtime),
    ];
    for (id, pairs, mtime) in fixtures {
        let map: BTreeMap<String, &str> =
            pairs.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect();
        write_entry_with_mtime(kb_dir, id, &map, *mtime)?;
    }

    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "notes",
        root_dir: kb_dir,
        schema: &schema,
        schema_raw: &kb_yaml,
    })?;
    Ok(idx)
}

#[test]
fn date_only_entries_do_not_falsely_match_subday_since_around_utc_midnight() -> TestResult {
    let tmp = TempDir::new()?;
    let idx = seed_midnight_kb(&tmp.path().join("notes"))?;

    // Reference clock: 2026-12-18T00:05:00Z (7:05 PM EST on Dec 17).
    // `--since 15m` cutoff is 2026-12-17T23:50:00Z.
    let now_s = utc_epoch(2026, 12, 18, 0, 5, 0);
    let planner = QueryPlanner::default().with_now_s(now_s);
    let scope = ReadScope::from_kbs(["notes"]);
    let query_ids = |since: Option<&str>, until: Option<&str>| -> TestResult<Vec<String>> {
        let out = planner.execute_query(
            &idx,
            "lib",
            &scope,
            &QueryRequest {
                since: since.map(str::to_owned),
                until: until.map(str::to_owned),
                sort: Some("id:asc".into()),
                limit: 50,
                ..QueryRequest::default()
            },
        )?;
        Ok(out.hits.into_iter().map(|h| h.id).collect())
    };

    let expected_recent = vec![
        "date-only-recent-mtime",
        "date-only-recent-tz-updated",
        "date-only-recent-updated",
        "ts-recent",
    ];
    assert_eq!(query_ids(Some("15m"), None)?, expected_recent);
    assert_eq!(query_ids(Some("1h"), None)?, expected_recent);
    assert_eq!(
        query_ids(Some("2026-12-17T23:50:00Z"), None)?,
        expected_recent
    );
    assert_eq!(
        query_ids(Some("2026-12-17T23:50:00Z"), Some("2026-12-18T00:05:00Z"))?,
        expected_recent
    );

    assert_eq!(
        query_ids(Some("2026-12-18"), None)?,
        vec![
            "date-only-old",
            "date-only-recent-mtime",
            "date-only-recent-tz-updated",
            "date-only-recent-updated",
            "date-only-updated-day",
            "ts-recent",
        ]
    );
    assert_eq!(
        query_ids(Some("7d"), None)?,
        vec![
            "date-only-old",
            "date-only-recent-mtime",
            "date-only-recent-tz-updated",
            "date-only-recent-updated",
            "date-only-updated-day",
            "last-week",
            "ts-old",
            "ts-recent",
        ]
    );
    assert_eq!(
        query_ids(None, Some("2026-12-17"))?,
        vec!["last-week", "november", "ts-old"]
    );
    Ok(())
}
