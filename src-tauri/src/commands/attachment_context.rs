//! Fair multi-source conversation attachment context builder.
//!
//! Replaces naive oldest-first truncation (where a long first file could
//! displace every later attachment) with:
//! - Guaranteed per-source budget allocation (redistributing surplus from short
//!   attachments to longer ones).
//! - Priority boosting for attachments explicitly referenced by filename, stem,
//!   or revision cues (e.g. `amended`, `revised`, `v2`) in the current prompt.
//! - Query-relevant chunk retrieval for oversized documents, falling back to
//!   head + tail excerpts when query overlap is low so end-of-document terms
//!   are not silently dropped.
//! - Explicit coverage/truncation metadata so the model can cite line ranges
//!   and state when content was omitted.
//! - Context-window-aware budget scaling with safe caps for small local models.

use std::collections::{HashMap, HashSet};

use crate::storage::AttachmentRecord;

const MIN_ATTACHMENT_BUDGET_BYTES: usize = 4_000;
const FALLBACK_ATTACHMENT_BUDGET_BYTES: usize = 16_000;
const MAX_ATTACHMENT_BUDGET_BYTES: usize = 64_000;
const MIN_PER_SOURCE_FLOOR_BYTES: usize = 256;
const TARGET_CHUNK_BYTES: usize = 480;
const MAX_CHUNK_BYTES: usize = 900;

const REVISION_CUES: &[&str] = &[
    "amended",
    "amendment",
    "revised",
    "revision",
    "updated",
    "update",
    "latest",
    "final",
    "addendum",
    "redline",
    "v2",
    "v3",
    "v4",
    "v5",
    "rev2",
    "rev3",
];

const STOP_WORDS: &[&str] = &[
    "the", "and", "for", "that", "this", "with", "from", "are", "was", "were", "have", "has",
    "had", "not", "but", "what", "which", "who", "whom", "when", "where", "why", "how", "can",
    "could", "would", "should", "will", "shall", "may", "might", "into", "onto", "upon", "about",
    "over", "under", "between", "through", "during", "before", "after", "above", "below", "each",
    "all", "any", "both", "more", "most", "other", "some", "such", "only", "own", "same", "than",
    "too", "very", "just", "compare", "diff", "difference", "between", "check", "tell", "give",
    "please", "file", "files", "doc", "docs", "document", "documents", "attachment", "attachments",
];

/// Compute a safe UTF-8 byte budget for conversation attachments from the
/// active model's context window.
///
/// Scales at roughly 25% of `context_window` tokens (~3 bytes/token), clamped
/// to `[4_000, 64_000]` bytes so small local models are not overflowed and
/// large-context models can compare multiple long inputs cleanly.
pub(crate) fn attachment_text_budget(context_window: u64) -> usize {
    if context_window == 0 {
        return FALLBACK_ATTACHMENT_BUDGET_BYTES;
    }
    let scaled = context_window
        .saturating_mul(3)
        .saturating_div(4)
        .min(MAX_ATTACHMENT_BUDGET_BYTES as u64) as usize;
    scaled.max(MIN_ATTACHMENT_BUDGET_BYTES)
}

/// Build the formatted `## Conversation Attachments` section body for the
/// system prompt, or `None` when no attachment has non-empty extracted text.
pub(crate) fn build_attachment_context(
    attachments: &[AttachmentRecord],
    user_query: &str,
    context_window: u64,
) -> Option<String> {
    let budget = attachment_text_budget(context_window);
    build_attachment_context_with_budget(attachments, user_query, budget)
}

pub(crate) fn build_attachment_context_with_budget(
    attachments: &[AttachmentRecord],
    user_query: &str,
    total_budget: usize,
) -> Option<String> {
    if total_budget == 0 {
        return None;
    }

    let query_lower = user_query.to_lowercase();
    let query_terms = extract_terms(user_query);
    let query_term_set: HashSet<String> = query_terms.iter().cloned().collect();
    let query_has_revision_cue = query_terms
        .iter()
        .any(|t| REVISION_CUES.contains(&t.as_str()));

    struct Candidate<'a> {
        original_index: usize,
        filename: &'a str,
        text: &'a str,
        priority: u8, // 0 = normal, 1 = revision cue match, 2 = explicit filename/stem match
        weight: usize,
    }

    let mut candidates: Vec<Candidate<'_>> = attachments
        .iter()
        .enumerate()
        .filter_map(|(idx, att)| {
            let text = att.extracted_text.trim();
            if text.is_empty() {
                return None;
            }
            let priority = filename_priority(
                &att.filename,
                &query_lower,
                &query_term_set,
                query_has_revision_cue,
            );
            let weight = match priority {
                2 => 20, // Explicit filename/stem reference gets 2x weight
                1 => 15, // Revision-cue match gets 1.5x weight
                _ => 10,
            };
            Some(Candidate {
                original_index: idx,
                filename: &att.filename,
                text,
                priority,
                weight,
            })
        })
        .collect();

    if candidates.is_empty() {
        return None;
    }

    // Put explicitly referenced / revision-matched files first, preserving
    // original order within each priority tier.
    candidates.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then_with(|| a.original_index.cmp(&b.original_index))
    });

    let sizes: Vec<usize> = candidates.iter().map(|c| c.text.len()).collect();
    let weights: Vec<usize> = candidates.iter().map(|c| c.weight).collect();
    let allocations = allocate_budgets(&sizes, &weights, total_budget);

    let mut entries: Vec<String> = Vec::with_capacity(candidates.len());
    for (cand, alloc) in candidates.iter().zip(allocations.iter().copied()) {
        let rendered = format_attachment_entry(
            cand.filename,
            cand.text,
            alloc,
            &query_term_set,
            cand.priority > 0,
        );
        entries.push(rendered);
    }

    let mut out = String::new();
    out.push_str(
        "All non-empty attachments are included below with fair budget allocation. \
         Entries marked \"partial\" or \"truncated\" omit unselected sections; cite filenames \
         and line ranges shown, and state clearly if needed content was not included.\n",
    );
    out.push_str(&entries.join("\n"));
    Some(out)
}

/// Allocate `total_budget` bytes across sources fairly using weighted shares,
/// a guaranteed per-source floor (so a long first or referenced file never
/// starves later files), and iterative redistribution of unused surplus from
/// short attachments.
fn allocate_budgets(sizes: &[usize], weights: &[usize], total_budget: usize) -> Vec<usize> {
    let n = sizes.len();
    if n == 0 {
        return Vec::new();
    }
    if total_budget == 0 {
        return vec![0; n];
    }

    let floor = (total_budget / n).min(MIN_PER_SOURCE_FLOOR_BYTES);
    let mut alloc = vec![0usize; n];
    let mut remaining = total_budget;

    // Step 1: guarantee each source up to `min(size, floor)`.
    for i in 0..n {
        let give = sizes[i].min(floor);
        alloc[i] = give;
        remaining = remaining.saturating_sub(give);
    }

    // Step 2: iteratively distribute remaining budget proportionally by weight
    // across attachments that still have unmet bytes.
    while remaining > 0 {
        let unsatisfied: Vec<usize> = (0..n).filter(|&i| alloc[i] < sizes[i]).collect();
        if unsatisfied.is_empty() {
            break;
        }
        let total_weight: usize = unsatisfied.iter().map(|&i| weights[i].max(1)).sum();
        let mut distributed = 0usize;

        for &i in &unsatisfied {
            let need = sizes[i] - alloc[i];
            let share = ((remaining as u128) * (weights[i].max(1) as u128)
                / (total_weight as u128)) as usize;
            let give = share.min(need);
            if give > 0 {
                alloc[i] += give;
                distributed += give;
            }
        }

        if distributed == 0 {
            // Integer rounding left fewer bytes than total_weight; hand out 1
            // byte at a time to unsatisfied sources in priority order.
            for &i in &unsatisfied {
                if remaining == 0 {
                    break;
                }
                alloc[i] += 1;
                remaining -= 1;
            }
            break;
        }

        remaining = remaining.saturating_sub(distributed);
    }

    alloc
}

fn contains_identifier(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
    let hbytes = haystack.as_bytes();
    let mut start = 0usize;
    while let Some(rel) = haystack[start..].find(needle) {
        let pos = start + rel;
        let end = pos + needle.len();
        let left_ok = pos == 0 || !is_ident(hbytes[pos - 1]);
        let right_ok = end == hbytes.len() || !is_ident(hbytes[end]);
        if left_ok && right_ok {
            return true;
        }
        start = ceil_char_boundary(haystack, pos + 1);
        if start >= haystack.len() {
            break;
        }
    }
    false
}

fn filename_priority(
    filename: &str,
    query_lower: &str,
    query_terms: &HashSet<String>,
    query_has_revision_cue: bool,
) -> u8 {
    let fname_lower = filename.to_lowercase();
    if fname_lower.is_empty() {
        return 0;
    }

    // Exact filename mention in the prompt (boundary-aware).
    if fname_lower.len() >= 3 && contains_identifier(query_lower, &fname_lower) {
        return 2;
    }

    // Stem mention (e.g. "quote_b_amended" from "quote_b_amended.txt"),
    // boundary-aware so "quote_a_amended_v2.txt" does not falsely match "quote_a".
    let stem = fname_lower
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(&fname_lower);
    if stem.len() >= 4 && contains_identifier(query_lower, stem) {
        return 2;
    }

    // Specific stem tokens (split on non-alphanumeric).
    let stem_tokens: Vec<String> = extract_terms(stem);
    let has_specific_stem_match = stem_tokens
        .iter()
        .any(|tok| tok.len() >= 4 && !REVISION_CUES.contains(&tok.as_str()) && query_terms.contains(tok));
    let has_revision_match = stem_tokens
        .iter()
        .any(|tok| REVISION_CUES.contains(&tok.as_str()) && query_terms.contains(tok));

    if has_specific_stem_match && has_revision_match {
        return 2;
    }
    if has_revision_match {
        return 1;
    }
    if query_has_revision_cue
        && stem_tokens
            .iter()
            .any(|tok| REVISION_CUES.contains(&tok.as_str()))
    {
        return 1;
    }
    if has_specific_stem_match {
        return 1;
    }

    0
}

#[derive(Clone, Debug)]
struct Chunk<'a> {
    index: usize,
    start_byte: usize,
    start_line: usize,
    end_line: usize,
    text: &'a str,
}

fn format_attachment_entry(
    filename: &str,
    text: &str,
    budget: usize,
    query_terms: &HashSet<String>,
    prioritized: bool,
) -> String {
    let total_bytes = text.len();
    let total_lines = text.lines().count().max(1);
    let prio_tag = if prioritized { "; prioritized" } else { "" };

    if total_bytes <= budget {
        return format!(
            "- {filename} [complete: {total_bytes}/{total_bytes} bytes, lines 1-{total_lines}{prio_tag}]:\n{text}"
        );
    }

    let chunks = chunk_document(text);
    let scored: Vec<(usize, usize)> = chunks
        .iter()
        .map(|c| (c.index, score_chunk(c.text, query_terms)))
        .collect();
    let has_query_hits = scored.iter().any(|(_, score)| *score > 0);

    if has_query_hits {
        let selected = select_relevant_chunks(&chunks, &scored, budget);
        if !selected.is_empty() {
            let (body, included_bytes, ranges) = render_selected_chunks(&selected);
            return format!(
                "- {filename} [partial: {included_bytes}/{total_bytes} bytes, lines {ranges}, query-matched excerpts{prio_tag}; truncated]:\n{body}"
            );
        }
    }

    // Fallback: head + tail excerpt so crucial terms at the end are preserved.
    let (body, included_bytes, ranges) = build_head_tail_excerpt(text, budget);
    format!(
        "- {filename} [partial: {included_bytes}/{total_bytes} bytes, lines {ranges}, head+tail excerpt{prio_tag}; truncated]:\n{body}"
    )
}

fn chunk_document(text: &str) -> Vec<Chunk<'_>> {
    let mut chunks = Vec::new();
    let mut current_start = 0usize;
    let mut current_start_line = 1usize;
    let mut current_end = 0usize;
    let mut current_end_line = 0usize;
    let mut line_no = 0usize;
    let mut cursor = 0usize;

    for raw_line in text.split_inclusive('\n') {
        line_no += 1;
        let line_start = cursor;
        let line_end = cursor + raw_line.len();
        cursor = line_end;

        // If a single line is itself huge (e.g. minified or continuous CJK),
        // split it safely on UTF-8 char boundaries.
        if raw_line.len() > MAX_CHUNK_BYTES {
            if current_end > current_start {
                flush_chunk(
                    text,
                    &mut chunks,
                    current_start,
                    current_end,
                    current_start_line,
                    current_end_line,
                );
            }
            let mut sub_start = line_start;
            while sub_start < line_end {
                let target = (sub_start + TARGET_CHUNK_BYTES).min(line_end);
                let mut sub_end = floor_char_boundary(text, target);
                if sub_end <= sub_start {
                    sub_end = ceil_char_boundary(text, (sub_start + 1).min(line_end));
                }
                flush_chunk(text, &mut chunks, sub_start, sub_end, line_no, line_no);
                sub_start = sub_end;
            }
            current_start = line_end;
            current_end = line_end;
            current_start_line = line_no + 1;
            current_end_line = line_no;
            continue;
        }

        let is_blank = raw_line.trim().is_empty();
        if current_end == current_start {
            if !is_blank {
                current_start = line_start;
                current_start_line = line_no;
                current_end = line_end;
                current_end_line = line_no;
            }
            continue;
        }

        let projected = line_end - current_start;
        if is_blank && (current_end - current_start) >= TARGET_CHUNK_BYTES / 2 {
            flush_chunk(
                text,
                &mut chunks,
                current_start,
                current_end,
                current_start_line,
                current_end_line,
            );
            current_start = line_end;
            current_end = line_end;
            current_start_line = line_no + 1;
            current_end_line = line_no;
        } else if projected > MAX_CHUNK_BYTES {
            flush_chunk(
                text,
                &mut chunks,
                current_start,
                current_end,
                current_start_line,
                current_end_line,
            );
            current_start = line_start;
            current_start_line = line_no;
            current_end = line_end;
            current_end_line = line_no;
        } else {
            current_end = line_end;
            current_end_line = line_no;
        }
    }

    if current_end > current_start {
        flush_chunk(
            text,
            &mut chunks,
            current_start,
            current_end,
            current_start_line,
            current_end_line,
        );
    }

    chunks
}

fn flush_chunk<'a>(
    text: &'a str,
    chunks: &mut Vec<Chunk<'a>>,
    start: usize,
    end: usize,
    sline: usize,
    eline: usize,
) {
    if end <= start {
        return;
    }
    let slice = &text[start..end];
    if slice.trim().is_empty() {
        return;
    }
    let idx = chunks.len();
    chunks.push(Chunk {
        index: idx,
        start_byte: start,
        start_line: sline.max(1),
        end_line: eline.max(sline.max(1)),
        text: slice,
    });
}

fn score_chunk(chunk_text: &str, query_terms: &HashSet<String>) -> usize {
    if query_terms.is_empty() {
        return 0;
    }
    let chunk_lower = chunk_text.to_lowercase();
    let chunk_terms: HashMap<String, usize> = {
        let mut counts = HashMap::new();
        for tok in extract_terms(&chunk_lower) {
            *counts.entry(tok).or_insert(0) += 1;
        }
        counts
    };

    let mut score = 0usize;
    for term in query_terms {
        if let Some(&freq) = chunk_terms.get(term) {
            // Reward distinct query terms strongly, with mild diminishing
            // bonus for repeats inside the same chunk.
            score += 10 + freq.min(3);
        } else if term.len() >= 4 && chunk_lower.contains(term.as_str()) {
            // Substring match helps for hyphenated words, codes, or CJK terms.
            score += 6;
        }
    }
    score
}

fn select_relevant_chunks<'a>(
    chunks: &'a [Chunk<'a>],
    scored: &[(usize, usize)],
    budget: usize,
) -> Vec<&'a Chunk<'a>> {
    if chunks.is_empty() || budget == 0 {
        return Vec::new();
    }

    let mut ranked: Vec<(usize, usize)> = scored.iter().copied().filter(|(_, s)| *s > 0).collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let mut picked_indices: HashSet<usize> = HashSet::new();
    let mut used = 0usize;

    // 1. Always take the highest-scoring chunks first.
    for (idx, _score) in &ranked {
        let chunk = &chunks[*idx];
        let len = chunk.text.len();
        if used + len <= budget {
            picked_indices.insert(*idx);
            used += len;
        }
    }

    // 2. If nothing fit whole (e.g. tight budget smaller than any chunk),
    // return an empty vec so the caller can fall back to a head+tail slice.
    // Wait: better yet, try the very best chunk truncated if budget is small.
    if picked_indices.is_empty() {
        return Vec::new();
    }

    // 3. If there is still headroom, preserve head and tail context chunks
    // (preferring tail first when not already present so late terms aren't lost).
    let tail_idx = chunks.len() - 1;
    if !picked_indices.contains(&tail_idx) {
        let tail_len = chunks[tail_idx].text.len();
        if used + tail_len <= budget {
            picked_indices.insert(tail_idx);
            used += tail_len;
        }
    }
    if !picked_indices.contains(&0) {
        let head_len = chunks[0].text.len();
        if used + head_len <= budget {
            picked_indices.insert(0);
            used += head_len;
        }
    }

    // 4. Fill any leftover space with remaining chunks nearest to the best hits.
    if used < budget {
        for chunk in chunks {
            if picked_indices.contains(&chunk.index) {
                continue;
            }
            let len = chunk.text.len();
            if used + len <= budget {
                picked_indices.insert(chunk.index);
                used += len;
            }
        }
    }

    // Return in original document order for coherent reading/citation.
    let mut selected: Vec<&Chunk<'_>> = picked_indices.into_iter().map(|i| &chunks[i]).collect();
    selected.sort_by_key(|c| c.start_byte);
    selected
}

fn render_selected_chunks(selected: &[&Chunk<'_>]) -> (String, usize, String) {
    let mut body = String::new();
    let mut included_bytes = 0usize;
    let mut ranges: Vec<String> = Vec::new();

    for (i, chunk) in selected.iter().enumerate() {
        if i > 0 {
            let prev = selected[i - 1];
            if chunk.index > prev.index + 1 {
                body.push_str("\n[... omitted ...]\n");
            } else if !body.ends_with('\n') {
                body.push('\n');
            }
        }
        let piece = chunk.text.trim_end_matches('\n');
        body.push_str(piece);
        included_bytes += chunk.text.len();
        ranges.push(format_line_range(chunk.start_line, chunk.end_line));
    }

    (body, included_bytes, ranges.join(" + "))
}

fn build_head_tail_excerpt(text: &str, budget: usize) -> (String, usize, String) {
    let total_bytes = text.len();
    let total_lines = text.lines().count().max(1);

    if total_bytes <= budget {
        return (
            text.to_string(),
            total_bytes,
            format_line_range(1, total_lines),
        );
    }

    let head_budget = budget / 2;
    let tail_budget = budget.saturating_sub(head_budget);

    let head_end = snap_head_end(text, head_budget);
    let tail_start = snap_tail_start(text, total_bytes.saturating_sub(tail_budget), head_end);

    let head = text[..head_end].trim_end();
    let tail = text[tail_start..].trim_start();

    let head_end_line = count_lines_inclusive(&text[..head_end]).max(1);
    let tail_start_line = count_lines_before(text, tail_start).max(1);

    if tail_start <= head_end || tail.is_empty() {
        let slice = text[..head_end].trim_end();
        return (
            slice.to_string(),
            slice.len(),
            format_line_range(1, head_end_line),
        );
    }

    let included_bytes = head.len() + tail.len();
    let body = format!("{head}\n[... omitted ...]\n{tail}");
    let ranges = format!(
        "{} + {}",
        format_line_range(1, head_end_line),
        format_line_range(tail_start_line, total_lines)
    );
    (body, included_bytes, ranges)
}

fn snap_head_end(text: &str, limit: usize) -> usize {
    let mut end = floor_char_boundary(text, limit.min(text.len()));
    if end == 0 && !text.is_empty() {
        end = ceil_char_boundary(text, 1);
    }
    // Prefer snapping back to a newline if it preserves most of the slice.
    if let Some(nl) = text[..end].rfind('\n') {
        if nl >= end * 3 / 4 {
            return nl + 1;
        }
    }
    end
}

fn snap_tail_start(text: &str, raw_start: usize, min_start: usize) -> usize {
    let clamped = raw_start.max(min_start).min(text.len());
    let start = ceil_char_boundary(text, clamped);
    // Prefer advancing to the next newline if it preserves most of the slice.
    let window = text.len().saturating_sub(start);
    if let Some(nl_rel) = text[start..].find('\n') {
        if nl_rel <= window / 4 && start + nl_rel + 1 <= text.len() {
            return start + nl_rel + 1;
        }
    }
    start
}

fn format_line_range(start: usize, end: usize) -> String {
    if start >= end {
        start.to_string()
    } else {
        format!("{start}-{end}")
    }
}

fn count_lines_inclusive(s: &str) -> usize {
    s.lines().count()
}

fn count_lines_before(text: &str, byte_idx: usize) -> usize {
    let safe = floor_char_boundary(text, byte_idx.min(text.len()));
    text[..safe].bytes().filter(|&b| b == b'\n').count() + 1
}

/// Returns the largest index `<= idx` that lies on a UTF-8 char boundary.
fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

/// Returns the smallest index `>= idx` that lies on a UTF-8 char boundary.
fn ceil_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

fn extract_terms(input: &str) -> Vec<String> {
    let mut terms = Vec::new();
    let mut buf = String::new();

    let flush = |buf: &mut String, terms: &mut Vec<String>| {
        if buf.is_empty() {
            return;
        }
        let tok = std::mem::take(buf).to_lowercase();
        let char_len = tok.chars().count();
        // Keep CJK / non-ASCII tokens even when short (e.g. 2 kanji), and keep
        // ASCII tokens of length >= 2 (e.g. "v2", "q4") excluding stop words.
        let keep = if !tok.is_ascii() {
            char_len >= 2
        } else {
            char_len >= 2 && !STOP_WORDS.contains(&tok.as_str())
        };
        if keep {
            terms.push(tok);
        }
    };

    for ch in input.chars() {
        if ch.is_alphanumeric() {
            buf.push(ch);
        } else {
            flush(&mut buf, &mut terms);
        }
    }
    flush(&mut buf, &mut terms);
    terms
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_attachment(id: &str, filename: &str, text: &str) -> AttachmentRecord {
        AttachmentRecord {
            id: id.to_string(),
            conversation_id: Some("conv-1".to_string()),
            project_id: None,
            message_id: None,
            filename: filename.to_string(),
            mime_type: "text/plain".to_string(),
            file_path: None,
            extracted_text: text.to_string(),
            image_base64: None,
            byte_size: text.len() as i64,
            created_at: "2026-12-19T00:00:00Z".to_string(),
        }
    }

    fn long_quote(label: &str, filler_lines: usize, tail_clause: &str) -> String {
        let mut s = format!("{label} header: standard vendor terms and conditions.\n");
        for i in 1..=filler_lines {
            s.push_str(&format!(
                "Section {i}: General delivery obligations, packaging guidelines, and routine scheduling notes for {label}.\n"
            ));
        }
        s.push_str(&format!("\nFinal Clause: {tail_clause}\n"));
        s
    }

    #[test]
    fn budget_scales_with_context_window_and_caps_safely() {
        assert_eq!(attachment_text_budget(0), FALLBACK_ATTACHMENT_BUDGET_BYTES);
        assert_eq!(attachment_text_budget(4_096), MIN_ATTACHMENT_BUDGET_BYTES);
        assert_eq!(attachment_text_budget(8_192), 6_144);
        assert_eq!(attachment_text_budget(32_768), 24_576);
        assert_eq!(attachment_text_budget(128_000), MAX_ATTACHMENT_BUDGET_BYTES);
        assert_eq!(attachment_text_budget(200_000), MAX_ATTACHMENT_BUDGET_BYTES);
    }

    #[test]
    fn two_long_quotes_preserve_end_terms_without_starving_either() {
        let quote_a = long_quote(
            "Quote A",
            120,
            "ALPHA_END_TERM indemnification cap is $50,000 net-30.",
        );
        let quote_b = long_quote(
            "Quote B",
            120,
            "BETA_END_TERM indemnification cap is $120,000 net-60.",
        );
        let attachments = vec![
            make_attachment("1", "quote_a.txt", &quote_a),
            make_attachment("2", "quote_b.txt", &quote_b),
        ];

        // Budget smaller than a single file (~12k each -> 4k total), so the old
        // naive loop would drop Quote B completely and drop Quote A's end.
        let ctx = build_attachment_context_with_budget(
            &attachments,
            "Compare the final clauses in both quotes",
            4_000,
        )
        .expect("context should be built");

        assert!(ctx.contains("quote_a.txt"), "Quote A must be present");
        assert!(ctx.contains("quote_b.txt"), "Quote B must not be starved");
        assert!(
            ctx.contains("ALPHA_END_TERM"),
            "Quote A end term must be preserved"
        );
        assert!(
            ctx.contains("BETA_END_TERM"),
            "Quote B end term must be preserved"
        );
        assert!(ctx.contains("partial:"), "should report partial coverage");
        assert!(ctx.contains("truncated"), "should mark truncated entries");
    }

    #[test]
    fn reverse_attachment_order_keeps_both_sources_and_end_terms() {
        let quote_a = long_quote(
            "Quote A",
            120,
            "ALPHA_PENALTY late delivery penalty is 5% per week.",
        );
        let quote_b = long_quote(
            "Quote B",
            120,
            "BETA_PENALTY late delivery penalty is 2% per week.",
        );
        let attachments = vec![
            make_attachment("2", "quote_b.txt", &quote_b),
            make_attachment("1", "quote_a.txt", &quote_a),
        ];

        let ctx = build_attachment_context_with_budget(
            &attachments,
            "What is the late delivery penalty?",
            4_000,
        )
        .expect("context should be built");

        assert!(ctx.contains("quote_a.txt"));
        assert!(ctx.contains("quote_b.txt"));
        assert!(ctx.contains("ALPHA_PENALTY"));
        assert!(ctx.contains("BETA_PENALTY"));
    }

    #[test]
    fn amended_quote_referenced_by_user_is_prioritized_first() {
        let quote_a = long_quote("Quote A", 120, "Original total price is $10,000.");
        let quote_b = long_quote("Quote B", 120, "Second vendor total price is $11,000.");
        let quote_amended = long_quote(
            "Quote A Amended",
            120,
            "AMENDED_PRICE updated total price is $9,200 with expedited shipping.",
        );

        let attachments = vec![
            make_attachment("1", "quote_a.txt", &quote_a),
            make_attachment("2", "quote_b.txt", &quote_b),
            make_attachment("3", "quote_a_amended_v2.txt", &quote_amended),
        ];

        let ctx = build_attachment_context_with_budget(
            &attachments,
            "Check the amended quote_a_amended_v2.txt price against the others",
            4_500,
        )
        .expect("context should be built");

        let pos_amended = ctx
            .find("quote_a_amended_v2.txt")
            .expect("amended file must be included");
        let pos_a = ctx.find("quote_a.txt").expect("quote_a must be included");
        let pos_b = ctx.find("quote_b.txt").expect("quote_b must be included");

        assert!(
            pos_amended < pos_a && pos_amended < pos_b,
            "referenced amended quote should appear first"
        );
        assert!(ctx.contains("prioritized"));
        assert!(ctx.contains("AMENDED_PRICE"));
    }

    #[test]
    fn multibyte_utf8_japanese_and_emoji_never_panic_or_split() {
        let jp_body = "契約条件の確認項目：日本語のテキストと絵文字🎉🚀🔥を大量に含む長いドキュメント。\n"
            .repeat(120)
            + "末尾の重要条項：違約金上限は500万円です✅";
        let emoji_body = "🌟✨💡📦🛡️".repeat(500) + "\nEND_EMOJI_MARKER🎯";

        let attachments = vec![
            make_attachment("1", "keiyaku_日本語.txt", &jp_body),
            make_attachment("2", "notes_emoji.txt", &emoji_body),
        ];

        // Use odd/unaligned budgets to stress UTF-8 boundary snapping.
        for budget in [513usize, 1_001, 2_003, 4_007] {
            let ctx = build_attachment_context_with_budget(
                &attachments,
                "違約金上限と END_EMOJI_MARKER を確認して",
                budget,
            )
            .expect("context should succeed for multibyte UTF-8");
            assert!(ctx.contains("keiyaku_日本語.txt"));
            assert!(ctx.contains("notes_emoji.txt"));
        }
    }

    #[test]
    fn low_overlap_query_falls_back_to_head_and_tail() {
        let doc = long_quote(
            "Master Agreement",
            100,
            "TAIL_ONLY_GOVERNING_LAW California arbitration.",
        );
        let attachments = vec![make_attachment("1", "agreement.txt", &doc)];

        let ctx = build_attachment_context_with_budget(&attachments, "xyzzyqqq", 1_500)
            .expect("context should be built");

        assert!(ctx.contains("head+tail excerpt"));
        assert!(ctx.contains("Master Agreement header"));
        assert!(ctx.contains("TAIL_ONLY_GOVERNING_LAW"));
    }

    #[test]
    fn short_attachment_surplus_is_redistributed_to_long_attachment() {
        let short_doc = "Short note: approved.";
        let long_doc = long_quote("Detailed Spec", 80, "SPEC_END_REQUIREMENT TLS 1.3 required.");
        let attachments = vec![
            make_attachment("1", "short.txt", short_doc),
            make_attachment("2", "spec.txt", &long_doc),
        ];

        let ctx = build_attachment_context_with_budget(&attachments, "summarize", 4_000)
            .expect("context should be built");

        assert!(ctx.contains("short.txt [complete:"));
        assert!(ctx.contains("Short note: approved."));
        assert!(ctx.contains("spec.txt"));
        assert!(ctx.contains("SPEC_END_REQUIREMENT"));
    }

    #[test]
    fn empty_attachments_return_none() {
        let attachments = vec![
            make_attachment("1", "blank1.txt", "   \n\t  "),
            make_attachment("2", "blank2.txt", ""),
        ];
        assert!(build_attachment_context_with_budget(&attachments, "hello", 4_000).is_none());
    }
}
