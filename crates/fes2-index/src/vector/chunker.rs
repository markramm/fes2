//! Splits an entry into overlapping passages for embedding, and the vector arithmetic the store
//! needs: L2 normalisation, dot products and the byte encoding of `f32` vectors.

/// Default maximum characters per passage chunk. See ADR-0004 §2.
pub const DEFAULT_CHUNK_MAX_CHARS: usize = 800;
/// Default character overlap between consecutive passage chunks. See ADR-0004 §2.
pub const DEFAULT_CHUNK_OVERLAP_CHARS: usize = 160;

/// One passage of an entry, with its character offsets into the entry body. Consecutive passages
/// overlap. See ADR-0004 §1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassageChunk {
    pub chunk_index: usize,
    pub char_start: usize,
    pub char_end: usize,
    pub text: String,
}

/// Splits an entry into overlapping passages with a contextual header,
/// recording exact `char_start..char_end` Unicode scalar offsets into `body`.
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
    let chars: Vec<char> = body.chars().collect();
    let Some(first_non_ws) = chars.iter().position(|c| !c.is_whitespace()) else {
        return vec![PassageChunk {
            chunk_index: 0,
            char_start: 0,
            char_end: 0,
            text: header,
        }];
    };
    let last_non_ws = chars
        .iter()
        .rposition(|c| !c.is_whitespace())
        .map_or(first_non_ws, |idx| idx + 1);

    let header_chars = header.chars().count();
    let body_budget = max_chars.saturating_sub(header_chars).max(200);
    let step = body_budget.saturating_sub(overlap_chars).max(120);

    if last_non_ws.saturating_sub(first_non_ws) <= body_budget {
        let slice: String = chars[first_non_ws..last_non_ws].iter().collect();
        return vec![PassageChunk {
            chunk_index: 0,
            char_start: first_non_ws,
            char_end: last_non_ws,
            text: format!("{header}{slice}"),
        }];
    }

    let mut chunks = Vec::new();
    let mut start = first_non_ws;
    let mut idx = 0usize;
    while start < last_non_ws {
        let mut end = (start + body_budget).min(last_non_ws);
        if end < last_non_ws {
            if let Some(ws) = find_word_boundary(&chars, start, end) {
                end = ws;
            }
        }
        let slice: String = chars[start..end].iter().collect();
        chunks.push(PassageChunk {
            chunk_index: idx,
            char_start: start,
            char_end: end,
            text: format!("{header}{slice}"),
        });
        idx += 1;
        if end >= last_non_ws {
            break;
        }
        let next_start = (start + step).min(end);
        start = if next_start <= start { end } else { next_start };
    }
    chunks
}

/// Extracts a compact display snippet from `body` at `[char_start..char_end]`.
pub fn extract_passage_snippet(body: &str, char_start: usize, char_end: usize) -> Option<String> {
    if char_end <= char_start {
        return None;
    }
    let slice: String = body
        .chars()
        .skip(char_start)
        .take(char_end - char_start)
        .collect();
    let normalized = slice.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() {
        return None;
    }
    let max_preview = 320usize;
    let mut preview: String = normalized.chars().take(max_preview).collect();
    let truncated = normalized.chars().count() > max_preview;
    if body.chars().take(char_start).any(|c| !c.is_whitespace()) {
        preview = format!("... {preview}");
    }
    if truncated {
        preview.push_str(" ...");
    }
    Some(preview)
}

/// L2-normalizes a slice in-place so dot products equal exact cosine similarity.
pub fn l2_normalize(vec: &mut [f32]) {
    let norm_sq: f64 = vec.iter().map(|&v| f64::from(v) * f64::from(v)).sum();
    let norm = norm_sq.sqrt();
    if norm > 1e-12 {
        let inv = (1.0 / norm) as f32;
        for v in vec.iter_mut() {
            *v *= inv;
        }
    }
}

/// Encodes an `f32` vector into little-endian bytes for SQLite `BLOB` storage.
pub fn f32_slice_to_le_bytes(vals: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(vals.len() * 4);
    for &v in vals {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    bytes
}

/// Computes pure-Rust exact dot product between two `f32` slices.
pub fn dot_product(a: &[f32], b: &[f32]) -> f64 {
    if a.len() != b.len() {
        return 0.0;
    }
    a.iter()
        .zip(b.iter())
        .map(|(&x, &y)| f64::from(x) * f64::from(y))
        .sum()
}

/// Computes exact dot product against little-endian `f32` `BLOB` bytes with zero heap allocation.
pub fn dot_product_le_bytes(query: &[f32], blob: &[u8]) -> Option<f64> {
    if blob.len() != query.len() * 4 {
        return None;
    }
    let (chunks, _) = blob.as_chunks::<4>();
    let mut acc = 0.0_f64;
    for (&q, chunk) in query.iter().zip(chunks.iter()) {
        let val = f32::from_le_bytes(*chunk);
        acc += f64::from(q) * f64::from(val);
    }
    Some(acc)
}

fn find_word_boundary(chars: &[char], start: usize, end: usize) -> Option<usize> {
    let search_from = start + (end - start) / 2;
    (search_from..end)
        .rev()
        .find(|&pos| chars[pos].is_whitespace())
}

#[cfg(test)]
mod tests {
    use super::{
        chunk_entry_passages, dot_product, dot_product_le_bytes, extract_passage_snippet,
        f32_slice_to_le_bytes, l2_normalize, DEFAULT_CHUNK_MAX_CHARS, DEFAULT_CHUNK_OVERLAP_CHARS,
    };

    #[test]
    fn chunker_records_exact_overlapping_char_offsets() {
        let para_a = "alpha ".repeat(140);
        let para_b = "beta ".repeat(140);
        let body = format!("  {para_a}\n\n{para_b}  ");
        let chunks = chunk_entry_passages(
            "research",
            "note",
            "Long Analysis",
            Some("Overview"),
            &body,
            (DEFAULT_CHUNK_MAX_CHARS, DEFAULT_CHUNK_OVERLAP_CHARS),
        );
        assert!(
            chunks.len() >= 2,
            "expected multiple chunks, got {}",
            chunks.len()
        );
        assert_eq!(chunks[0].chunk_index, 0);
        assert!(
            chunks[1].char_start < chunks[0].char_end,
            "expected overlap"
        );
        let body_chars: Vec<char> = body.chars().collect();
        for ch in &chunks {
            let expected_slice: String = body_chars[ch.char_start..ch.char_end].iter().collect();
            assert!(
                ch.text.ends_with(&expected_slice),
                "chunk {} text mismatch at {}..{}",
                ch.chunk_index,
                ch.char_start,
                ch.char_end
            );
        }
        let snip = extract_passage_snippet(&body, chunks[1].char_start, chunks[1].char_end)
            .expect("snippet");
        assert!(snip.starts_with("... "));
    }

    #[test]
    fn l2_normalized_dot_product_matches_le_bytes_scan() {
        let mut a = vec![3.0_f32, 4.0, 0.0, 0.0];
        let mut b = vec![3.0_f32, 4.0, 0.0, 0.0];
        let mut c = vec![0.0_f32, 0.0, 1.0, 0.0];
        l2_normalize(&mut a);
        l2_normalize(&mut b);
        l2_normalize(&mut c);
        assert!((dot_product(&a, &b) - 1.0).abs() < 1e-6);
        assert!(dot_product(&a, &c).abs() < 1e-6);
        let blob_b = f32_slice_to_le_bytes(&b);
        let sim = dot_product_le_bytes(&a, &blob_b).expect("matching dim");
        assert!((sim - 1.0).abs() < 1e-6);
        assert!(dot_product_le_bytes(&a, &[0_u8; 4]).is_none());
    }
}
