use chrono::Utc;
use fes2_model::{KbSchema, MetaAnchorTarget, MetaKind, MetaRecord};
use fes2_patch::{compute_target_hash, parse_entry};
use fes2_protocols::{normalize_address, parse_temporal_bounds, project_entry_protocols};
use std::collections::BTreeMap;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn make_verif(
    id: &str,
    value_hash: Option<String>,
    verdict: Option<&str>,
    source_ref: Option<&str>,
    tier: Option<&str>,
    supersedes: Option<&str>,
) -> MetaRecord {
    let mut data = BTreeMap::new();
    if let Some(t) = tier {
        data.insert("source_tier".into(), serde_json::json!(t));
    }
    data.insert("as_of".into(), serde_json::json!("2025-04-01"));
    MetaRecord {
        id: id.into(),
        ts: Utc::now(),
        author: "auditor".into(),
        kind: MetaKind::Verification,
        target: "entry".into(),
        quote: None,
        value_hash,
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref: source_ref.map(str::to_owned),
        scope: None,
        verdict: verdict.map(str::to_owned),
        resolved: false,
        supersedes: supersedes.map(str::to_owned),
        data,
        note: "audit".into(),
    }
}

#[test]
fn temporal_leap_year_offsets_and_malformed_dates() -> TestResult {
    // Leap-year February (29 days) vs non-leap-year February (28 days)
    let (s24, e24, p24) = parse_temporal_bounds("2024-02").ok_or("2024-02 failed")?;
    let (s23, e23, p23) = parse_temporal_bounds("2023-02").ok_or("2023-02 failed")?;
    assert_eq!(p24, "month");
    assert_eq!(p23, "month");
    assert_eq!(e24 - s24, 29 * 86_400);
    assert_eq!(e23 - s23, 28 * 86_400);

    // December year rollover
    let (s_dec, e_dec, p_dec) = parse_temporal_bounds("2024-12").ok_or("2024-12 failed")?;
    assert_eq!(p_dec, "month");
    assert_eq!(e_dec - s_dec, 31 * 86_400);

    // Leap day YYYY-MM-DD valid in 2024, rejected in 2023
    let (sd, ed, pd) = parse_temporal_bounds("2024-02-29").ok_or("2024-02-29 failed")?;
    assert_eq!(pd, "day");
    assert_eq!(ed - sd, 86_400);
    assert!(parse_temporal_bounds("2023-02-29").is_none());

    // RFC3339 with non-UTC offsets normalize to identical UTC epoch seconds
    let (s_est, e_est, p_est) =
        parse_temporal_bounds("2025-03-15T14:30:00-05:00").ok_or("est failed")?;
    let (s_cet, e_cet, p_cet) =
        parse_temporal_bounds("2025-03-15T21:30:00+02:00").ok_or("cet failed")?;
    let (s_utc, e_utc, p_utc) =
        parse_temporal_bounds("2025-03-15T19:30:00Z").ok_or("utc failed")?;
    assert_eq!(
        (p_est, p_cet, p_utc),
        ("timestamp", "timestamp", "timestamp")
    );
    assert_eq!(s_est, s_utc);
    assert_eq!(s_cet, s_utc);
    assert_eq!(e_est, s_utc + 1);
    assert_eq!(e_cet, s_utc + 1);
    assert_eq!(e_utc, s_utc + 1);

    // Malformed dates return None cleanly without panicking
    for bad in [
        "",
        "   ",
        "not-a-date",
        "2024-13",
        "2024-00",
        "2023-02-29",
        "2024-02-30",
        "abcd",
        "2024-02-01T99:00:00Z",
    ] {
        assert!(
            parse_temporal_bounds(bad).is_none(),
            "expected None for {bad:?}"
        );
    }
    Ok(())
}

#[test]
fn skips_malformed_dates_coordinates_and_numbers_without_panicking() -> TestResult {
    let yaml = r#"version: 2
name: edge
types:
  record:
    protocols:
      temporal: { point: happened_on, start: started_at, end: ended_at }
      locatable: { lat: lat, lon: lon, address: address, country: country }
      quantifiable: { value: amount, unit: USD, kind: total }
    fields:
      happened_on: { type: text }
      started_at: { type: text }
      ended_at: { type: text }
      lat: { type: text }
      lon: { type: text }
      address: { type: text }
      country: { type: text }
      amount: { type: text }
"#;
    let schema = KbSchema::parse_yaml(yaml)?;
    let tspec = schema.types.get("record");

    // All malformed values -> cleanly skipped
    let bad_md = concat!(
        "---\n",
        "id: r-bad\n",
        "title: Bad Values\n",
        "type: record\n",
        "happened_on: \"not-a-date\"\n",
        "started_at: \"2023-02-29\"\n",
        "ended_at: \"bad-end\"\n",
        "lat: \"95.5\"\n",
        "lon: \"200.0\"\n",
        "amount: \"not-a-number\"\n",
        "---\n\nBody.\n"
    );
    let parsed_bad = parse_entry(bad_md)?;
    let proj_bad = project_entry_protocols("edge", "r-bad", tspec, &parsed_bad, &[]);
    assert!(proj_bad.temporal.is_empty());
    assert!(proj_bad.locations.is_empty());
    assert!(proj_bad.quantities.is_empty());

    // NaN / Inf / partial coords + valid address falls back to address precision without panicking
    let mixed_md = concat!(
        "---\n",
        "id: r-mixed\n",
        "title: Mixed Values\n",
        "type: record\n",
        "started_at: \"2025-05-01T10:00:00+03:00\"\n",
        "ended_at: \"not-a-date\"\n",
        "lat: \"NaN\"\n",
        "lon: \"inf\"\n",
        "address: \" 42 Wallaby Way, \"\n",
        "amount: \"inf\"\n",
        "---\n\nBody.\n"
    );
    let parsed_mixed = parse_entry(mixed_md)?;
    let proj_mixed = project_entry_protocols("edge", "r-mixed", tspec, &parsed_mixed, &[]);
    assert_eq!(proj_mixed.temporal.len(), 1);
    assert!(proj_mixed.temporal[0].end_open);
    assert_eq!(proj_mixed.temporal[0].end_excl_s, i64::MAX);
    assert_eq!(proj_mixed.locations.len(), 1);
    assert_eq!(proj_mixed.locations[0].precision, "address");
    assert_eq!(
        proj_mixed.locations[0].normalized_address.as_deref(),
        Some("42 wallaby way")
    );
    assert!(proj_mixed.locations[0].lat.is_none());
    assert!(proj_mixed.quantities.is_empty());
    assert_eq!(normalize_address("  42   Wallaby Way.; "), "42 wallaby way");
    Ok(())
}

#[test]
fn financial_alias_matches_quantifiable_and_summable_edge_cases() -> TestResult {
    let yaml = r#"version: 2
name: fin
types:
  q_item:
    protocols:
      quantifiable:
        entries:
          - { slot: amt, value: amount, unit: currency, kind: obligated, as_of: report_date, period: fiscal_year, denominator: per_unit }
          - { slot: rate_auto, value: daily_rate, unit: USD, kind: RATE }
          - { slot: rate_override, value: daily_rate, unit: USD, kind: per_diem, summable: true }
          - { slot: ext_override, value: amount, unit: USD, kind: ceiling, summable: false }
          - { slot: pct_auto, value: share_pct, unit: PCT, kind: pct }
    fields:
      amount: { type: number }
      daily_rate: { type: number }
      share_pct: { type: number }
      currency: { type: text }
      report_date: { type: text }
      fiscal_year: { type: text }
      per_unit: { type: text }
  f_item:
    protocols:
      financial:
        entries:
          - { slot: amt, value: amount, unit: currency, kind: obligated, as_of: report_date, period: fiscal_year, denominator: per_unit }
          - { slot: rate_auto, value: daily_rate, unit: USD, kind: RATE }
          - { slot: rate_override, value: daily_rate, unit: USD, kind: per_diem, summable: true }
          - { slot: ext_override, value: amount, unit: USD, kind: ceiling, summable: false }
          - { slot: pct_auto, value: share_pct, unit: PCT, kind: pct }
    fields:
      amount: { type: number }
      daily_rate: { type: number }
      share_pct: { type: number }
      currency: { type: text }
      report_date: { type: text }
      fiscal_year: { type: text }
      per_unit: { type: text }
"#;
    let schema = KbSchema::parse_yaml(yaml)?;
    let md_q = concat!(
        "---\n",
        "id: item-1\n",
        "title: Item 1\n",
        "type: q_item\n",
        "amount: 1234.56789\n",
        "daily_rate: 89.5\n",
        "share_pct: 12.25\n",
        "currency: \"eur\"\n",
        "report_date: \"2025-01-15\"\n",
        "fiscal_year: \"FY25\"\n",
        "per_unit: \"household\"\n",
        "---\n\nBody.\n"
    );
    let md_f = md_q.replace("type: q_item", "type: f_item");
    let pq = parse_entry(md_q)?;
    let pf = parse_entry(&md_f)?;
    let proj_q = project_entry_protocols("fin", "item-1", schema.types.get("q_item"), &pq, &[]);
    let proj_f = project_entry_protocols("fin", "item-1", schema.types.get("f_item"), &pf, &[]);
    assert_eq!(proj_q.quantities, proj_f.quantities);
    assert_eq!(proj_q.quantities.len(), 5);

    let amt = &proj_q.quantities[0];
    assert_eq!(amt.unit, "EUR");
    assert_eq!(amt.value_micros, 1_234_567_890);
    assert!(amt.summable);
    assert_eq!(amt.as_of.as_deref(), Some("2025-01-15"));
    assert_eq!(amt.period.as_deref(), Some("FY25"));
    assert_eq!(amt.denominator.as_deref(), Some("household"));

    assert!(!proj_q.quantities[1].summable); // RATE -> false
    assert!(proj_q.quantities[2].summable); // per_diem overridden summable: true
    assert!(!proj_q.quantities[3].summable); // ceiling overridden summable: false
    assert!(!proj_q.quantities[4].summable); // pct -> false
    Ok(())
}

#[test]
fn universal_aliases_and_verification_states_without_protocol_opt_in() -> TestResult {
    let md_orig = concat!(
        "---\n",
        "id: plain-1\n",
        "title: Plain Note\n",
        "type: note\n",
        "aliases: [\"Acme Corp\", \"  acme   corp  \", \"ACME\"]\n",
        "---\n\nOriginal claim text.\n"
    );
    let parsed_orig = parse_entry(md_orig)?;
    let h_orig = compute_target_hash(&parsed_orig, &MetaAnchorTarget::Entry, None)?;

    let md_edited = md_orig.replace("Original claim text.", "Edited claim text.");
    let parsed_edited = parse_entry(&md_edited)?;
    let h_edited = compute_target_hash(&parsed_edited, &MetaAnchorTarget::Entry, None)?;

    let recs = vec![
        // v1 anchored to old body -> becomes stale after edit, AND superseded by v4
        make_verif(
            "v1",
            Some(h_orig.clone()),
            Some("verified"),
            Some("sec"),
            Some("1A"),
            None,
        ),
        // v2 anchored to old body, not superseded -> stale
        make_verif(
            "v2",
            Some(h_orig),
            Some("verified"),
            Some("sec"),
            Some("1B"),
            None,
        ),
        // v3 has verdict=wrong attempting to supersede v2, but non-promoting so v2 is NOT superseded
        make_verif(
            "v3",
            Some(h_edited.clone()),
            Some("wrong"),
            Some("sec"),
            Some("1A"),
            Some("v2"),
        ),
        // v4 promoting record anchored to current body -> fresh, and supersedes v1
        make_verif(
            "v4",
            Some(h_edited),
            Some("verified"),
            Some("sec"),
            Some("1A"),
            Some("v1"),
        ),
        // v5 unverified (no value_hash)
        make_verif(
            "v5",
            None,
            Some("unconfirmed"),
            Some("kb:other"),
            Some("3"),
            None,
        ),
    ];

    // Note: type_spec is None (no explicit protocol opt-in)
    let proj = project_entry_protocols("kb", "plain-1", None, &parsed_edited, &recs);
    assert_eq!(proj.aliases.len(), 2);
    assert_eq!(proj.aliases[0].normalized, "acme corp");
    assert_eq!(proj.aliases[1].normalized, "acme");

    let by_id: BTreeMap<&str, &fes2_protocols::VerificationRow> = proj
        .verifications
        .iter()
        .map(|v| (v.record_id.as_str(), v))
        .collect();
    assert_eq!(by_id["v1"].state, "superseded");
    assert_eq!(by_id["v2"].state, "stale");
    assert_eq!(by_id["v3"].state, "fresh");
    assert_eq!(by_id["v3"].verdict.as_deref(), Some("wrong"));
    assert_eq!(by_id["v4"].state, "fresh");
    assert_eq!(by_id["v5"].state, "unverified");
    assert_eq!(by_id["v5"].as_of.as_deref(), Some("2025-04-01"));
    Ok(())
}

#[test]
fn financial_adr0002_slot_aliases_and_scale_overflow_saturation() -> TestResult {
    let yaml = r#"version: 2
name: fin2
types:
  fin_entry:
    protocols:
      financial:
        entries:
          - { slot: grant, amount: total_award, currency: cur, kind_literal: obligated, fiscal_year: fy, denominator: recipient }
          - { slot: huge_pos, amount: huge_pos, currency: USD, kind_literal: cap }
          - { slot: huge_neg, amount: huge_neg, currency: USD, kind_literal: cap }
    fields:
      total_award: { type: number }
      cur: { type: text }
      fy: { type: text }
      huge_pos: { type: number }
      huge_neg: { type: number }
"#;
    let schema = KbSchema::parse_yaml(yaml)?;
    let md = concat!(
        "---\n",
        "id: fin-1\n",
        "title: ADR-0002 Financial Aliases\n",
        "type: fin_entry\n",
        "total_award: 75000.25\n",
        "cur: gbp\n",
        "fy: FY2026\n",
        "huge_pos: 1e305\n",
        "huge_neg: -1e305\n",
        "---\n\nBody.\n"
    );
    let parsed = parse_entry(md)?;
    let proj =
        project_entry_protocols("fin2", "fin-1", schema.types.get("fin_entry"), &parsed, &[]);
    assert_eq!(proj.quantities.len(), 3);
    assert_eq!(proj.quantities[0].slot, "grant");
    assert_eq!(proj.quantities[0].value_micros, 75_000_250_000);
    assert_eq!(proj.quantities[0].unit, "GBP");
    assert_eq!(proj.quantities[0].kind, "obligated");
    assert_eq!(proj.quantities[0].period.as_deref(), Some("FY2026"));
    assert_eq!(proj.quantities[0].denominator.as_deref(), Some("recipient"));
    assert_eq!(proj.quantities[1].value_micros, i64::MAX);
    assert_eq!(proj.quantities[2].value_micros, i64::MIN);
    Ok(())
}
