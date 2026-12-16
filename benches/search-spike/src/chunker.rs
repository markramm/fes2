/// Overlapping passage chunker for whole-entry vector indexing (ADR-0004 §1).
#[derive(Debug, Clone)]
pub struct PassageChunk {
    pub chunk_index: usize,
    pub text: String,
}

/// Splits an entry into overlapping passages with a contextual header,
/// avoiding the 500-character truncation anti-pattern.
pub fn chunk_entry_passages(
    kb: &str,
    entry_type: &str,
    title: &str,
    summary: Option<&str>,
    body: &str,
    limits: (usize, usize),
) -> Vec<PassageChunk> {
    let (max_chars, overlap_chars) = limits;
    let header = match summary {
        Some(s) if !s.trim().is_empty() => format!("[{kb}/{entry_type}] {title} — {s}\n"),
        _ => format!("[{kb}/{entry_type}] {title}\n"),
    };
    let clean_body = body.trim();
    if clean_body.is_empty() {
        return vec![PassageChunk {
            chunk_index: 0,
            text: header,
        }];
    }

    let body_budget = max_chars.saturating_sub(header.len()).max(200);
    let step = body_budget.saturating_sub(overlap_chars).max(120);
    let chars: Vec<char> = clean_body.chars().collect();
    if chars.len() <= body_budget {
        return vec![PassageChunk {
            chunk_index: 0,
            text: format!("{header}{clean_body}"),
        }];
    }

    let mut chunks = Vec::new();
    let mut start = 0usize;
    let mut idx = 0usize;
    while start < chars.len() {
        let mut end = (start + body_budget).min(chars.len());
        if end < chars.len() {
            if let Some(ws) = find_word_boundary(&chars, start, end) {
                end = ws;
            }
        }
        let slice: String = chars[start..end].iter().collect();
        chunks.push(PassageChunk {
            chunk_index: idx,
            text: format!("{header}{slice}"),
        });
        idx += 1;
        if end >= chars.len() {
            break;
        }
        let next_start = start + step;
        start = next_start.min(end);
    }
    chunks
}

/// Truncates an entry to 500 characters for ablation comparison against whole-entry chunking.
pub fn chunk_entry_truncated_500(kb: &str, entry_type: &str, title: &str, body: &str) -> String {
    let combined = format!("[{kb}/{entry_type}] {title}\n{}", body.trim());
    combined.chars().take(500).collect()
}

fn find_word_boundary(chars: &[char], start: usize, end: usize) -> Option<usize> {
    let search_from = start + (end - start) / 2;
    (search_from..end)
        .rev()
        .find(|&pos| chars[pos].is_whitespace())
}
