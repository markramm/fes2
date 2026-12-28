//! Rewrites bare `[[slug]]` wikilinks in an entry's body to name their KB, and reports each
//! rewrite and each link skipped as ambiguous or missing.

use crate::markdown_scan::scan_body_wikilink_spans;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WikilinkResolution {
    KeepInScope,
    Qualify {
        target_kb: String,
        target_id: String,
    },
    Ambiguous,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WikilinkRewrite {
    pub line: usize,
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewrittenWikilinks {
    pub content: String,
    pub changed: bool,
    pub rewrites: Vec<WikilinkRewrite>,
    pub ambiguous_skipped: usize,
    pub missing_skipped: usize,
}

/// Byte-preservingly qualifies bare `[[slug]]` wikilinks in prose while leaving
/// already-qualified links, code fences/spans, frontmatter, and aliases/anchors intact.
pub fn qualify_bare_wikilinks(
    raw: &str,
    mut resolve: impl FnMut(&str) -> WikilinkResolution,
) -> RewrittenWikilinks {
    let spans = scan_body_wikilink_spans(raw);
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let mut rewrites = Vec::new();
    let mut ambiguous_skipped = 0usize;
    let mut missing_skipped = 0usize;

    for span in spans {
        if span.kb.is_some() {
            continue;
        }
        match resolve(&span.raw_target) {
            WikilinkResolution::KeepInScope => {}
            WikilinkResolution::Ambiguous => ambiguous_skipped += 1,
            WikilinkResolution::Missing => missing_skipped += 1,
            WikilinkResolution::Qualify {
                target_kb,
                target_id,
            } => {
                let replacement = format!("{target_kb}:{target_id}");
                rewrites.push(WikilinkRewrite {
                    line: span.line,
                    from: span.raw_target,
                    to: replacement.clone(),
                });
                edits.push((span.target_byte_start, span.target_byte_end, replacement));
            }
        }
    }

    if edits.is_empty() {
        return RewrittenWikilinks {
            content: raw.to_owned(),
            changed: false,
            rewrites,
            ambiguous_skipped,
            missing_skipped,
        };
    }

    let extra: usize = edits.iter().map(|(_, _, rep)| rep.len()).sum();
    let mut out = String::with_capacity(raw.len() + extra);
    let mut cursor = 0usize;
    for (start, end, rep) in edits {
        out.push_str(&raw[cursor..start]);
        out.push_str(&rep);
        cursor = end;
    }
    out.push_str(&raw[cursor..]);

    RewrittenWikilinks {
        content: out,
        changed: true,
        rewrites,
        ambiguous_skipped,
        missing_skipped,
    }
}
