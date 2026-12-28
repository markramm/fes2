//! Turns the arguments of `fes query`, `tags`, `timeline`, `link` and `migrate` into engine
//! requests.

use crate::cli::query_args::{LinkArgs, MigrateArgs, QueryArgs, TagsArgs, TimelineArgs};
use crate::cli::timeline_parse::{parse_timeline_bound, parse_timeline_range};
use fes2_model::param_bounds::{validate_query_limit, validate_query_offset};
use fes2_model::{
    ErrorCode, FesError, MetaKind, MigrateRequest, PatchOp, PatchRequest, QueryRequest, Request,
    SearchMode, WhereClause,
};
use std::path::{Path, PathBuf};

pub(crate) fn build_query_request(q: QueryArgs) -> Result<Request, FesError> {
    if q.batch {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "query --batch cannot be nested inside 'fes batch'",
        ));
    }
    build_query_request_inner(q).map(Request::Query)
}

pub(crate) fn build_query_request_inner(q: QueryArgs) -> Result<QueryRequest, FesError> {
    let has_group_by = q.group_by.as_deref().is_some_and(|g| !g.trim().is_empty());
    validate_query_limit(q.limit, has_group_by || q.facets_only)?;
    validate_query_offset(q.offset)?;
    let mut where_clauses = Vec::with_capacity(q.where_clauses.len());
    for raw in &q.where_clauses {
        where_clauses.push(WhereClause::parse_expr(raw)?);
    }
    let entry_types: Vec<String> = q
        .entry_types
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    let entry_type = (entry_types.len() == 1).then(|| entry_types[0].clone());

    let exclude_types = parse_strict_exclusion_list(q.exclude_types, "--exclude-type")?;
    let exclude_tags = parse_strict_exclusion_list(q.exclude_tags, "--exclude-tag")?;
    let exclude_kbs = parse_strict_exclusion_list(q.exclude_kbs, "--exclude-kb")?;

    let tags: Vec<String> = q
        .tags
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    let tag = (tags.len() == 1).then(|| tags[0].clone());

    let fields: Vec<String> = q
        .fields
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();

    let (has_meta, meta_kinds) = parse_query_meta_filters(q.has_meta.as_deref(), &q.meta_kinds)?;

    Ok(QueryRequest {
        kbs: q.kbs,
        text: q.text,
        mode: q.mode.into(),
        rerank: q.rerank,
        min_score: q.min_score,
        entry_type,
        entry_types,
        exclude_types,
        tag,
        tags,
        exclude_tags,
        exclude_kbs,
        where_clauses,
        epistemic_filter: q.epistemic.map(Into::into),
        has_meta,
        meta_kinds,
        group_by: q.group_by,
        sort: q.sort,
        since: q.since,
        until: q.until,
        include_fields: q.include_fields,
        with_meta_fields: q.with_meta_fields,
        fields,
        facets_only: q.facets_only,
        limit: q.limit,
        offset: q.offset,
    })
}

fn parse_strict_exclusion_list(items: Vec<String>, flag: &str) -> Result<Vec<String>, FesError> {
    let mut out = Vec::with_capacity(items.len());
    for raw in items {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("query {flag} value cannot be empty"),
            ));
        }
        out.push(trimmed.to_owned());
    }
    Ok(out)
}

fn parse_query_meta_filters(
    has_meta_opt: Option<&str>,
    raw_kinds: &[String],
) -> Result<(bool, Vec<String>), FesError> {
    let mut has_meta = false;
    let mut meta_kinds = Vec::new();
    if let Some(raw) = has_meta_opt {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "query --has-meta kind cannot be empty",
            ));
        }
        has_meta = true;
        if !trimmed.eq_ignore_ascii_case("any") {
            let kind_str = MetaKind::parse(trimmed)?.as_str().to_owned();
            if !meta_kinds.contains(&kind_str) {
                meta_kinds.push(kind_str);
            }
        }
    }
    for raw in raw_kinds {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "query --meta-kind cannot be empty",
            ));
        }
        let kind_str = MetaKind::parse(trimmed)?.as_str().to_owned();
        has_meta = true;
        if !meta_kinds.contains(&kind_str) {
            meta_kinds.push(kind_str);
        }
    }
    Ok((has_meta, meta_kinds))
}

pub(crate) fn build_tags_request(t: TagsArgs) -> Result<Request, FesError> {
    let mut where_clauses = Vec::with_capacity(t.where_clauses.len());
    for raw in &t.where_clauses {
        where_clauses.push(WhereClause::parse_expr(raw)?);
    }
    let entry_types = clean_non_empty(t.entry_types);
    let entry_type = (entry_types.len() == 1).then(|| entry_types[0].clone());
    Ok(Request::Query(QueryRequest {
        kbs: t.kbs,
        text: None,
        mode: SearchMode::Lexical,
        rerank: false,
        min_score: None,
        entry_type,
        entry_types,
        exclude_types: Vec::new(),
        tag: None,
        tags: Vec::new(),
        exclude_tags: Vec::new(),
        exclude_kbs: Vec::new(),
        where_clauses,
        epistemic_filter: None,
        has_meta: false,
        meta_kinds: Vec::new(),
        group_by: Some("tags".to_owned()),
        sort: None,
        since: t.since,
        until: t.until,
        include_fields: false,
        with_meta_fields: false,
        fields: Vec::new(),
        facets_only: true,
        limit: 0,
        offset: 0,
    }))
}

pub(crate) fn build_timeline_request(t: TimelineArgs) -> Result<Request, FesError> {
    validate_query_limit(t.limit, false)?;
    validate_query_offset(t.offset)?;
    let mut where_clauses = Vec::with_capacity(t.where_clauses.len());
    for raw in &t.where_clauses {
        where_clauses.push(WhereClause::parse_expr(raw)?);
    }
    let (range_since, range_until) = match t.range.as_deref() {
        Some(raw) => parse_timeline_range(raw)?,
        None => (None, None),
    };
    let flag_since = t
        .since
        .as_deref()
        .map(|s| parse_timeline_bound(s, false))
        .transpose()?;
    let flag_until = t
        .until
        .as_deref()
        .map(|u| parse_timeline_bound(u, true))
        .transpose()?;
    let chosen_since = flag_since.or(range_since);
    let chosen_until = flag_until.or(range_until);
    if let (Some(s), Some(u)) = (&chosen_since, &chosen_until) {
        if s.1 >= u.2 {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "invalid inverted timeline range: '{}' is after '{}'",
                    s.0, u.0
                ),
            ));
        }
    }
    let mut since = chosen_since.map(|b| b.0);
    let until = chosen_until.map(|b| b.0);
    if since.is_none() && until.is_none() {
        since = Some("0000-01-01".to_owned());
    }

    let entry_types = clean_non_empty(t.entry_types);
    let entry_type = (entry_types.len() == 1).then(|| entry_types[0].clone());
    let tags = clean_non_empty(t.tags);
    let tag = (tags.len() == 1).then(|| tags[0].clone());
    let mut fields = clean_non_empty(t.fields);
    if fields.is_empty() && !t.include_fields {
        fields.push("date".to_owned());
    }

    Ok(Request::Query(QueryRequest {
        kbs: t.kbs,
        text: None,
        mode: SearchMode::Lexical,
        rerank: false,
        min_score: None,
        entry_type,
        entry_types,
        exclude_types: Vec::new(),
        tag,
        tags,
        exclude_tags: Vec::new(),
        exclude_kbs: Vec::new(),
        where_clauses,
        epistemic_filter: t.epistemic.map(Into::into),
        has_meta: false,
        meta_kinds: Vec::new(),
        group_by: None,
        sort: Some(t.sort.unwrap_or_else(|| "date:asc".to_owned())),
        since,
        until,
        include_fields: t.include_fields,
        with_meta_fields: false,
        fields,
        facets_only: false,
        limit: t.limit,
        offset: t.offset,
    }))
}

pub(crate) fn build_link_request(l: LinkArgs) -> Result<Request, FesError> {
    let field = l.rel.trim().to_owned();
    let target = l.dst.trim().to_owned();
    if field.is_empty() || target.is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "link requires non-empty <REL> and <DST>",
        ));
    }
    if matches!(
        field.as_str(),
        "id" | "title" | "type" | "summary" | "tags" | "aliases"
    ) {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("'{field}' is a universal base field, not a relation field; use `fes patch` instead"),
        ));
    }
    Ok(Request::Patch(PatchRequest {
        kb: l.kb,
        id: l.src,
        expect_hash: l.expect_hash,
        expect_body_hash: l.expect_body_hash,
        expect_frontmatter_hash: l.expect_frontmatter_hash,
        reason: None,
        ops: vec![PatchOp::Append {
            field,
            value: serde_json::Value::String(target),
        }],
        dry_run: l.dry_run,
        force: false,
        validate_link_targets: !l.force,
    }))
}

fn clean_non_empty(items: Vec<String>) -> Vec<String> {
    items
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}

pub(crate) fn build_migrate_request(m: MigrateArgs, base_cwd: &Path) -> Result<Request, FesError> {
    if m.legacy_pin_ids || m.legacy_id_strategy.is_some() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "`--pin-ids` / `--id-strategy` moved out of `fes migrate` into the standalone legacy tool",
        )
        .with_suggestion(
            "From a FeS2 source checkout, run `python3 scripts/fes2-legacy-tools.py pin-ids <source> --dry-run` (or `--out <dir>` / `--in-place`).",
        ));
    }
    if m.legacy_qualify_cross_kb_links {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "`--qualify-cross-kb-links` moved out of `fes migrate` into the standalone legacy tool",
        )
        .with_suggestion(
            "From a FeS2 source checkout, run `python3 scripts/fes2-legacy-tools.py qualify-cross-kb-links <library-root> --dry-run` (or `--in-place`).",
        ));
    }
    if m.legacy_normalize_types || m.legacy_type_map.is_some() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "`--normalize-types` / `--type-map` were retired from `fes migrate`; FeS2 opens Format-1 KBs in place with native `aliases:` support in `kb.yaml`",
        )
        .with_suggestion(
            "Declare `aliases:` on types in `kb.yaml`, or inspect corpus fields from a FeS2 source checkout with `python3 scripts/fes2-legacy-tools.py propose-meta-fields <kb-dir>`.",
        ));
    }
    let resolve = |p: PathBuf| if p.is_absolute() { p } else { base_cwd.join(p) };
    Ok(Request::Migrate(MigrateRequest {
        source: resolve(m.source),
        out: m.out.map(resolve),
        in_place: m.in_place,
        force: m.force,
        dry_run: m.dry_run,
        max_entries: m.max_entries,
        kb_name: m.name,
        inline: m.inline,
    }))
}
