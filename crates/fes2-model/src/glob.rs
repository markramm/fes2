//! Glob matching on KB-relative paths (`*`, `?`, `[...]`, `**`): validates `ignore_globs` from
//! `kb.yaml` and decides which Markdown files are not entries (`README.md` and ignored paths).

use crate::error::{ErrorCode, FesError};

/// Returns `true` when `glob` contains an unclosed `[` character class.
pub fn has_unclosed_glob_bracket(glob: &str) -> bool {
    let mut in_bracket = false;
    for ch in glob.chars() {
        match ch {
            '[' if !in_bracket => in_bracket = true,
            ']' if in_bracket => in_bracket = false,
            _ => {}
        }
    }
    in_bracket
}

fn has_empty_glob_bracket(glob: &str) -> bool {
    glob.contains("[]") || glob.contains("[!]") || glob.contains("[^]")
}

/// Returns `true` when `raw` is a non-empty relative path/glob confined inside a KB root.
pub fn is_relative_kb_pattern(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let norm = trimmed.replace('\\', "/");
    if norm.starts_with('/') {
        return false;
    }
    let mut chars = norm.chars();
    if let (Some(first), Some(':')) = (chars.next(), chars.next()) {
        if first.is_ascii_alphabetic() {
            return false;
        }
    }
    !norm.split('/').any(|seg| seg == "..")
}

/// Validates `kb.yaml` top-level `ignore_globs` entries for emptiness, traversal, and bracket syntax.
pub fn validate_ignore_globs(globs: &[String]) -> Result<(), FesError> {
    for (idx, raw) in globs.iter().enumerate() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!("ignore_globs[{idx}] must not be empty"),
            ));
        }
        if !is_relative_kb_pattern(trimmed) {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "ignore_globs[{idx}] '{trimmed}' must be a relative pattern inside KB root without '..' or leading '/'"
                ),
            ));
        }
        if has_unclosed_glob_bracket(trimmed) {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!("ignore_globs[{idx}] has malformed glob '{trimmed}' (unclosed '[')"),
            ));
        }
        if has_empty_glob_bracket(trimmed) {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!("ignore_globs[{idx}] has malformed glob '{trimmed}' (empty '[]')"),
            ));
        }
        if trimmed.contains('{') || trimmed.contains('}') {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "ignore_globs[{idx}] '{trimmed}' uses unsupported '{{...}}' brace alternation; list separate patterns instead"
                ),
            ));
        }
    }
    Ok(())
}

fn normalize_glob_pattern(raw: &str) -> String {
    let norm = normalize_rel_path(raw);
    if let Some(prefix) = norm.strip_suffix('/') {
        let stripped = prefix.trim_end_matches('/');
        if !stripped.is_empty() {
            return format!("{stripped}/**");
        }
    }
    norm
}

impl crate::schema::KbSchema {
    /// Returns `true` when a Markdown file at `rel_path` is not an entry: a README or ignored.
    pub fn is_non_entry_path(&self, rel_path: &str) -> bool {
        crate::glob::is_readme_path(rel_path) || self.is_ignored_path(rel_path)
    }
}

/// Returns `true` when the file name is `README.md` in any letter case. A README is never an
/// entry in any folder, so it is never indexed and never a write target. See ADR-0055 §2.
pub fn is_readme_path(rel_path: &str) -> bool {
    rel_path
        .rsplit(['/', '\\'])
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case("readme.md"))
}

/// Returns `true` when `rel_path` matches any glob in `globs`.
pub fn is_ignored_by_globs(globs: &[String], rel_path: &str) -> bool {
    if globs.is_empty() {
        return false;
    }
    let clean = normalize_rel_path(rel_path);
    globs
        .iter()
        .any(|pat| glob_matches(&normalize_glob_pattern(pat), &clean))
}

/// Returns `true` when every descendant under `rel_dir` is guaranteed to match `globs`.
pub fn is_dir_ignored_by_globs(globs: &[String], rel_dir: &str) -> bool {
    if globs.is_empty() {
        return false;
    }
    let clean = normalize_rel_path(rel_dir);
    let trimmed = clean.trim_end_matches('/');
    if trimmed.is_empty() {
        return false;
    }
    globs
        .iter()
        .any(|pat| dir_fully_ignored(&normalize_glob_pattern(pat), trimmed))
}

fn dir_fully_ignored(pattern: &str, dir_rel: &str) -> bool {
    let norm_pat = normalize_glob_pattern(pattern);
    if norm_pat == "**" {
        return true;
    }
    if let Some(prefix) = norm_pat.strip_suffix("/**") {
        return glob_matches(prefix, dir_rel) || glob_matches(&norm_pat, dir_rel);
    }
    false
}

fn normalize_rel_path(raw: &str) -> String {
    let norm = raw.trim().replace('\\', "/");
    norm.trim_start_matches("./").to_owned()
}

/// Matches a relative path `candidate` against a glob `pattern` supporting `*`, `?`, `[...]`, and `**`.
pub fn glob_matches(pattern: &str, candidate: &str) -> bool {
    let norm_pat = normalize_glob_pattern(pattern);
    let norm_cand = normalize_rel_path(candidate);
    let mut pat_segs: Vec<&str> = norm_pat.split('/').collect();
    pat_segs.dedup_by(|a, b| *a == "**" && *b == "**");
    let cand_segs: Vec<&str> = norm_cand.split('/').collect();
    glob_segs_match(&pat_segs, &cand_segs)
}

/// Returns `true` when a directory `dir_rel` could contain descendants matching `pattern`.
pub fn dir_could_match_glob(pattern: &str, dir_rel: &str) -> bool {
    let norm_pat = normalize_glob_pattern(pattern);
    let norm_dir = normalize_rel_path(dir_rel);
    let mut pat_segs: Vec<&str> = norm_pat.split('/').collect();
    pat_segs.dedup_by(|a, b| *a == "**" && *b == "**");
    let dir_segs: Vec<&str> = norm_dir.split('/').filter(|s| !s.is_empty()).collect();
    glob_dir_prefix_matches(&pat_segs, &dir_segs)
}

fn glob_dir_prefix_matches(pat: &[&str], dir_cand: &[&str]) -> bool {
    match (pat.first(), dir_cand.first()) {
        (_, None) => !pat.is_empty(),
        (Some(&"**"), Some(_)) => true,
        (Some(p), Some(c)) => {
            segment_matches(p, c) && glob_dir_prefix_matches(&pat[1..], &dir_cand[1..])
        }
        (None, Some(_)) => false,
    }
}

fn glob_segs_match(pat: &[&str], cand: &[&str]) -> bool {
    match (pat.first(), cand.first()) {
        (None, None) => true,
        (Some(&"**"), _) => {
            glob_segs_match(&pat[1..], cand)
                || (!cand.is_empty() && glob_segs_match(pat, &cand[1..]))
        }
        (Some(p), Some(c)) => segment_matches(p, c) && glob_segs_match(&pat[1..], &cand[1..]),
        (Some(_), None) | (None, Some(_)) => false,
    }
}

enum GlobToken {
    Star,
    AnyChar,
    Char(char),
    Class {
        negated: bool,
        ranges: Vec<(char, char)>,
    },
}

impl GlobToken {
    fn matches_char(&self, ch: char) -> bool {
        match self {
            Self::Star => true,
            Self::AnyChar => true,
            Self::Char(expected) => ch == *expected,
            Self::Class { negated, ranges } => {
                let hit = ranges.iter().any(|(lo, hi)| ch >= *lo && ch <= *hi);
                if *negated {
                    !hit
                } else {
                    hit
                }
            }
        }
    }
}

fn tokenize_segment(pat: &str) -> Vec<GlobToken> {
    let chars: Vec<char> = pat.chars().collect();
    let mut tokens = Vec::with_capacity(chars.len());
    let mut i = 0usize;
    while i < chars.len() {
        match chars[i] {
            '*' => {
                tokens.push(GlobToken::Star);
                i += 1;
            }
            '?' => {
                tokens.push(GlobToken::AnyChar);
                i += 1;
            }
            '[' => {
                if let Some((tok, next_idx)) = parse_char_class(&chars, i) {
                    tokens.push(tok);
                    i = next_idx;
                } else {
                    tokens.push(GlobToken::Char('['));
                    i += 1;
                }
            }
            ch => {
                tokens.push(GlobToken::Char(ch));
                i += 1;
            }
        }
    }
    tokens
}

fn parse_char_class(chars: &[char], open_idx: usize) -> Option<(GlobToken, usize)> {
    let mut pos = open_idx + 1;
    let negated = chars.get(pos).is_some_and(|&c| c == '!' || c == '^');
    if negated {
        pos += 1;
    }
    let close_rel = chars[pos..].iter().position(|&c| c == ']')?;
    if close_rel == 0 {
        return None;
    }
    let end = pos + close_rel;
    let mut ranges = Vec::new();
    let mut idx = pos;
    while idx < end {
        if idx + 2 < end && chars[idx + 1] == '-' {
            let lo = chars[idx].min(chars[idx + 2]);
            let hi = chars[idx].max(chars[idx + 2]);
            ranges.push((lo, hi));
            idx += 3;
        } else {
            ranges.push((chars[idx], chars[idx]));
            idx += 1;
        }
    }
    Some((GlobToken::Class { negated, ranges }, end + 1))
}

fn segment_matches(pat: &str, text: &str) -> bool {
    let tokens = tokenize_segment(pat);
    let t: Vec<char> = text.chars().collect();
    let mut dp = vec![vec![false; t.len() + 1]; tokens.len() + 1];
    dp[0][0] = true;
    for i in 1..=tokens.len() {
        if matches!(tokens[i - 1], GlobToken::Star) {
            dp[i][0] = dp[i - 1][0];
        }
    }
    for i in 1..=tokens.len() {
        for j in 1..=t.len() {
            dp[i][j] = match &tokens[i - 1] {
                GlobToken::Star => dp[i - 1][j] || dp[i][j - 1],
                tok @ (GlobToken::AnyChar | GlobToken::Char(_) | GlobToken::Class { .. }) => {
                    dp[i - 1][j - 1] && tok.matches_char(t[j - 1])
                }
            };
        }
    }
    dp[tokens.len()][t.len()]
}

#[cfg(test)]
mod tests {
    use super::{
        dir_could_match_glob, glob_matches, is_dir_ignored_by_globs, is_ignored_by_globs,
        validate_ignore_globs,
    };
    use crate::ErrorCode;

    #[test]
    fn glob_matches_supports_double_star_wildcards_and_classes() {
        assert!(glob_matches("**/README*.md", "README.md"));
        assert!(glob_matches("**/README*.md", "docs/README-dev.md"));
        assert!(glob_matches("**/README*.md", "a/b/README.md"));
        assert!(!glob_matches("**/README*.md", "a/b/notes.md"));

        assert!(glob_matches("**/*.PROVENANCE.md", "foo.PROVENANCE.md"));
        assert!(glob_matches("**/*.PROVENANCE.md", "sub/bar.PROVENANCE.md"));
        assert!(glob_matches("datasets/**", "datasets/table.md"));
        assert!(glob_matches("datasets/**", "datasets/a/b/table.md"));
        assert!(!glob_matches("datasets/**", "notes/datasets/table.md"));

        assert!(glob_matches("notes/part-[0-9].md", "notes/part-3.md"));
        assert!(!glob_matches("notes/part-[0-9].md", "notes/part-a.md"));
        assert!(glob_matches("notes/part-[!0-9].md", "notes/part-a.md"));
        assert!(!glob_matches("notes/part-[!0-9].md", "notes/part-7.md"));
        assert!(glob_matches("notes/draft-[a-z].md", "notes/draft-k.md"));
        assert!(!glob_matches("notes/draft-[a-z].md", "notes/draft-K.md"));
        assert!(!glob_matches("notes/draft-[a-z].md", "notes/draft-5.md"));
        assert!(glob_matches("notes/part-[^0-9].md", "notes/part-z.md"));
        assert!(!glob_matches("notes/part-[^0-9].md", "notes/part-0.md"));
        assert!(dir_could_match_glob("docs/**/*.md", "docs"));
        assert!(dir_could_match_glob("docs/**/*.md", "docs/sub"));
        assert!(dir_could_match_glob("docs/part-[a-z]/*.md", "docs/part-m"));
        assert!(!dir_could_match_glob("docs/part-[a-z]/*.md", "docs/part-1"));
        assert!(dir_could_match_glob("docs/part-[!0-9]/*.md", "docs/part-a"));
        assert!(!dir_could_match_glob(
            "docs/part-[!0-9]/*.md",
            "docs/part-4"
        ));
    }

    #[test]
    fn validate_ignore_globs_rejects_empty_malformed_and_traversal() {
        assert!(validate_ignore_globs(&[
            "**/README*.md".into(),
            "**/*.PROVENANCE.md".into(),
            "datasets/**".into(),
            "notes/draft-[a-z].md".into(),
            "notes/item-[!0-9].md".into(),
        ])
        .is_ok());

        for bad in [
            "",
            "   ",
            "docs/[unclosed",
            "docs/[]",
            "docs/[!]",
            "docs/[^]",
            "../outside/*.md",
            "a/../b/*.md",
            "/etc/*.md",
            "C:/outside/*.md",
        ] {
            let err = validate_ignore_globs(&[bad.to_owned()]).unwrap_err();
            assert_eq!(err.code, ErrorCode::SchemaMismatch, "glob={bad:?}");
        }
    }

    #[test]
    fn ignored_dir_helper_matches_starstar_prefixes_safely() {
        let globs = vec!["datasets/**".to_owned(), "**/raw/**".to_owned()];
        assert!(is_dir_ignored_by_globs(&globs, "datasets"));
        assert!(is_dir_ignored_by_globs(&globs, "datasets/nested"));
        assert!(is_dir_ignored_by_globs(&globs, "sub/raw"));
        assert!(!is_dir_ignored_by_globs(&globs, "notes"));
        assert!(is_ignored_by_globs(&globs, "./datasets/x.md"));
    }
}
