//! Asynchronous & Zero-Freeze Multi-Project Full-Text Search & Replace (`Ctrl+Shift+F`).
//!
//! - Searches across all mounted `FileTree` projects (`multi_project_files`), overlaying any
//!   in-memory open/dirty [`Document`] buffers so unsaved edits are immediately searchable.
//! - Automatically skips binary files (NUL byte probe) and oversized files (`> 8 MB`).
//! - Runs searches asynchronously on a background worker thread with generation cancellation
//!   so the `120Hz` GPU UI thread never blocks even on `50,000+` file repositories.

use std::collections::HashMap;
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};

use crate::file_inspect::MAX_DIRECT_OPEN_BYTES;

const MAX_DISPLAYED_HITS: usize = 400;
const BINARY_PROBE_BYTES: usize = 4096;

/// Focused text box inside the Left `搜索` (`onetext.search`) panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchInputField {
    #[default]
    None,
    Query,
    Replace,
}

/// A single line match discovered across workspace projects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectSearchHit {
    pub project_name: String,
    pub file_path: PathBuf,
    pub display_rel: String,
    /// 0-based line index.
    pub row: u32,
    /// Exact UTF-8 byte range inside the full file/buffer.
    pub file_byte_range: Range<usize>,
    /// Trimmed single-line preview snippet for compact sidebar rendering.
    pub preview: String,
    /// UTF-8 byte range of the matched substring inside `preview`.
    pub preview_match_range: Range<usize>,
}

/// Snapshot of an open in-memory document passed to the search engine so unsaved buffer edits win over stale disk bytes.
#[derive(Clone, Debug)]
pub struct InMemoryDocOverlay {
    pub path: PathBuf,
    pub text: String,
}

#[derive(Clone, Debug, Default)]
pub struct SearchReport {
    pub generation: u64,
    pub hits: Vec<ProjectSearchHit>,
    pub total_matches: usize,
    pub files_matched: usize,
}

/// Persistent runtime state for the Left `搜索` (`Ctrl+Shift+F`) full-text search & replace panel.
pub struct ProjectSearchState {
    pub query: String,
    pub replace_text: String,
    pub case_sensitive: bool,
    pub active_field: SearchInputField,
    pub hits: Vec<ProjectSearchHit>,
    pub total_matches: usize,
    pub files_matched: usize,
    pub searching: bool,
    pub scroll_y_px: f32,
    generation: u64,
    rx: Option<Receiver<SearchReport>>,
}

impl Default for ProjectSearchState {
    fn default() -> Self {
        Self::new()
    }
}

impl ProjectSearchState {
    pub fn new() -> Self {
        Self {
            query: String::new(),
            replace_text: String::new(),
            case_sensitive: false,
            active_field: SearchInputField::None,
            hits: Vec::new(),
            total_matches: 0,
            files_matched: 0,
            searching: false,
            scroll_y_px: 0.0,
            generation: 0,
            rx: None,
        }
    }

    #[inline]
    pub fn is_input_focused(&self) -> bool {
        !matches!(self.active_field, SearchInputField::None)
    }

    pub fn active_input_mut(&mut self) -> Option<&mut String> {
        match self.active_field {
            SearchInputField::None => None,
            SearchInputField::Query => Some(&mut self.query),
            SearchInputField::Replace => Some(&mut self.replace_text),
        }
    }

    /// Launches a non-blocking background search across `workspace_files` + `overlays`.
    pub fn trigger_async_search(
        &mut self,
        proj_count: usize,
        workspace_files: Vec<(PathBuf, String, PathBuf)>,
        overlays: Vec<InMemoryDocOverlay>,
    ) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.scroll_y_px = 0.0;

        if self.query.is_empty() {
            self.hits.clear();
            self.total_matches = 0;
            self.files_matched = 0;
            self.searching = false;
            self.rx = None;
            return;
        }

        let query = self.query.clone();
        let case_sensitive = self.case_sensitive;
        let (tx, rx) = mpsc::channel();
        self.searching = true;
        self.rx = Some(rx);

        std::thread::spawn(move || {
            let report = execute_workspace_search(
                generation,
                &query,
                case_sensitive,
                proj_count,
                &workspace_files,
                &overlays,
            );
            let _ = tx.send(report);
        });
    }

    /// Synchronous search helper (ideal for headless unit tests & immediate post-replace refresh).
    pub fn run_search_sync(
        &mut self,
        proj_count: usize,
        workspace_files: &[(PathBuf, String, PathBuf)],
        overlays: &[InMemoryDocOverlay],
    ) {
        self.generation = self.generation.wrapping_add(1);
        self.scroll_y_px = 0.0;
        self.searching = false;
        self.rx = None;

        if self.query.is_empty() {
            self.hits.clear();
            self.total_matches = 0;
            self.files_matched = 0;
            return;
        }

        let report = execute_workspace_search(
            self.generation,
            &self.query,
            self.case_sensitive,
            proj_count,
            workspace_files,
            overlays,
        );
        self.hits = report.hits;
        self.total_matches = report.total_matches;
        self.files_matched = report.files_matched;
    }

    /// Polls completed background search results without blocking (`true` if UI should redraw).
    pub fn poll_results(&mut self) -> bool {
        let mut latest: Option<SearchReport> = None;
        if let Some(ref rx) = self.rx {
            while let Ok(rep) = rx.try_recv() {
                if rep.generation == self.generation {
                    latest = Some(rep);
                }
            }
        }
        if let Some(rep) = latest {
            self.hits = rep.hits;
            self.total_matches = rep.total_matches;
            self.files_matched = rep.files_matched;
            self.searching = false;
            self.rx = None;
            return true;
        }
        false
    }
}

/// Pure function executing full-text substring search over workspace files + unsaved overlays.
pub fn execute_workspace_search(
    generation: u64,
    query: &str,
    case_sensitive: bool,
    proj_count: usize,
    workspace_files: &[(PathBuf, String, PathBuf)],
    overlays: &[InMemoryDocOverlay],
) -> SearchReport {
    if query.is_empty() {
        return SearchReport {
            generation,
            ..Default::default()
        };
    }

    let overlay_map: HashMap<&Path, &str> = overlays
        .iter()
        .map(|o| (o.path.as_path(), o.text.as_str()))
        .collect();

    let needle_folded = if case_sensitive {
        String::new()
    } else {
        query.to_lowercase()
    };
    let needle = if case_sensitive {
        query
    } else {
        needle_folded.as_str()
    };
    if needle.is_empty() {
        return SearchReport {
            generation,
            ..Default::default()
        };
    }

    let mut hits = Vec::new();
    let mut total_matches = 0usize;
    let mut files_matched = 0usize;

    for (proj_root, proj_name, path) in workspace_files {
        let owned_disk;
        let content: &str = if let Some(&mem_txt) = overlay_map.get(path.as_path()) {
            mem_txt
        } else {
            let Ok(meta) = fs::metadata(path) else {
                continue;
            };
            if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_DIRECT_OPEN_BYTES {
                continue;
            }
            let Ok(bytes) = fs::read(path) else {
                continue;
            };
            let probe_end = bytes.len().min(BINARY_PROBE_BYTES);
            if bytes[..probe_end].contains(&0) {
                continue;
            }
            let Ok(s) = String::from_utf8(bytes) else {
                continue;
            };
            owned_disk = s;
            owned_disk.as_str()
        };

        let rel = path
            .strip_prefix(proj_root)
            .unwrap_or(path)
            .to_string_lossy();
        let display_rel = if proj_count > 1 {
            format!("{proj_name}/{rel}")
        } else {
            rel.into_owned()
        };

        let file_matches = scan_text_for_matches(
            content,
            query,
            needle,
            case_sensitive,
            proj_name,
            path,
            &display_rel,
            &mut hits,
        );
        if file_matches > 0 {
            files_matched += 1;
            total_matches += file_matches;
        }
    }

    // Also search any open file overlays that lie outside mounted projects!
    for ov in overlays {
        let already_covered = workspace_files.iter().any(|(_, _, p)| p == &ov.path);
        if already_covered {
            continue;
        }
        let display_rel = ov
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_string();
        let fm = scan_text_for_matches(
            &ov.text,
            query,
            needle,
            case_sensitive,
            "当前打开",
            &ov.path,
            &display_rel,
            &mut hits,
        );
        if fm > 0 {
            files_matched += 1;
            total_matches += fm;
        }
    }

    SearchReport {
        generation,
        hits,
        total_matches,
        files_matched,
    }
}

#[allow(clippy::too_many_arguments)]
fn scan_text_for_matches(
    content: &str,
    raw_query: &str,
    needle: &str,
    case_sensitive: bool,
    proj_name: &str,
    path: &Path,
    display_rel: &str,
    hits: &mut Vec<ProjectSearchHit>,
) -> usize {
    let mut file_match_count = 0usize;
    let mut line_byte_offset = 0usize;

    for (row_idx, raw_line) in content.split('\n').enumerate() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if !line.is_empty() {
            if case_sensitive {
                let mut search_from = 0usize;
                while let Some(rel_pos) = line[search_from..].find(raw_query) {
                    let m_start = search_from + rel_pos;
                    let m_end = m_start + raw_query.len();
                    file_match_count += 1;
                    if hits.len() < MAX_DISPLAYED_HITS {
                        let (preview, preview_match_range) =
                            build_compact_preview(line, m_start..m_end);
                        hits.push(ProjectSearchHit {
                            project_name: proj_name.to_string(),
                            file_path: path.to_path_buf(),
                            display_rel: display_rel.to_string(),
                            row: row_idx as u32,
                            file_byte_range: (line_byte_offset + m_start)
                                ..(line_byte_offset + m_end),
                            preview,
                            preview_match_range,
                        });
                    }
                    search_from = m_end.max(m_start + 1);
                    if search_from >= line.len() {
                        break;
                    }
                }
            } else {
                // Fast ASCII pre-check when query is pure ASCII
                for range in find_case_insensitive_ranges(line, needle) {
                    file_match_count += 1;
                    if hits.len() < MAX_DISPLAYED_HITS {
                        let (preview, preview_match_range) =
                            build_compact_preview(line, range.clone());
                        hits.push(ProjectSearchHit {
                            project_name: proj_name.to_string(),
                            file_path: path.to_path_buf(),
                            display_rel: display_rel.to_string(),
                            row: row_idx as u32,
                            file_byte_range: (line_byte_offset + range.start)
                                ..(line_byte_offset + range.end),
                            preview,
                            preview_match_range,
                        });
                    }
                }
            }
        }
        line_byte_offset += raw_line.len() + 1;
    }

    file_match_count
}

/// Finds non-overlapping case-insensitive match byte ranges inside `line` where `lower_needle` is already lowercased,
/// returning exact byte offsets into the original `line` (preserving UTF-8 char boundaries even when case folding changes byte lengths).
pub fn find_case_insensitive_ranges(line: &str, lower_needle: &str) -> Vec<Range<usize>> {
    if lower_needle.is_empty() || line.is_empty() {
        return Vec::new();
    }
    if line.is_ascii() && lower_needle.is_ascii() {
        let nb = lower_needle.as_bytes();
        let lb = line.as_bytes();
        if lb.len() < nb.len() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut i = 0usize;
        while i + nb.len() <= lb.len() {
            if lb[i..i + nb.len()].eq_ignore_ascii_case(nb) {
                out.push(i..i + nb.len());
                i += nb.len();
            } else {
                i += 1;
            }
        }
        return out;
    }

    // Full Unicode case-folded mapping back to original `line` byte offsets
    let mut folded = String::with_capacity(line.len());
    let mut folded_to_orig_start = Vec::with_capacity(line.len() + 1);
    let mut folded_to_orig_end = Vec::with_capacity(line.len() + 1);
    for (orig_idx, ch) in line.char_indices() {
        let orig_end = orig_idx + ch.len_utf8();
        for low_ch in ch.to_lowercase() {
            let prev_len = folded.len();
            folded.push(low_ch);
            for _ in prev_len..folded.len() {
                folded_to_orig_start.push(orig_idx);
                folded_to_orig_end.push(orig_end);
            }
        }
    }

    let mut out = Vec::new();
    let mut from = 0usize;
    while let Some(rel) = folded[from..].find(lower_needle) {
        let fs = from + rel;
        let fe = fs + lower_needle.len();
        if let (Some(&os), Some(&oe)) = (
            folded_to_orig_start.get(fs),
            folded_to_orig_end.get(fe.saturating_sub(1)),
        ) && line.is_char_boundary(os)
            && line.is_char_boundary(oe)
            && oe > os
        {
            out.push(os..oe);
        }
        from = fe.max(fs + 1);
        while from < folded.len() && !folded.is_char_boundary(from) {
            from += 1;
        }
    }
    out
}

/// Replaces all occurrences of `query` with `replacement` in `text`, returning `(new_text, count)`.
pub fn replace_all_in_text(
    text: &str,
    query: &str,
    replacement: &str,
    case_sensitive: bool,
) -> (String, usize) {
    if query.is_empty() || text.is_empty() {
        return (text.to_string(), 0);
    }
    if case_sensitive {
        let count = text.matches(query).count();
        if count == 0 {
            return (text.to_string(), 0);
        }
        return (text.replace(query, replacement), count);
    }

    let lower_needle = query.to_lowercase();
    let ranges = find_case_insensitive_ranges(text, &lower_needle);
    if ranges.is_empty() {
        return (text.to_string(), 0);
    }
    let count = ranges.len();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for r in ranges {
        if r.start >= cursor {
            out.push_str(&text[cursor..r.start]);
            out.push_str(replacement);
            cursor = r.end;
        }
    }
    out.push_str(&text[cursor..]);
    (out, count)
}

fn build_compact_preview(line: &str, match_range: Range<usize>) -> (String, Range<usize>) {
    let trimmed_start = line.len() - line.trim_start().len();
    let base_start = trimmed_start.min(match_range.start);
    // Keep up to ~24 bytes of leading context before the match so deeply indented lines stay readable
    let mut win_start = match_range.start.saturating_sub(24).max(base_start);
    while win_start < match_range.start && !line.is_char_boundary(win_start) {
        win_start += 1;
    }
    let mut win_end = (match_range.end + 72).min(line.len());
    while win_end < line.len() && !line.is_char_boundary(win_end) {
        win_end += 1;
    }

    let prefix = if win_start > trimmed_start { "..." } else { "" };
    let suffix = if win_end < line.trim_end().len() {
        "..."
    } else {
        ""
    };
    let slice = line[win_start..win_end].trim_end();
    let rel_s = prefix.len() + (match_range.start - win_start);
    let rel_e = (prefix.len() + (match_range.end - win_start)).min(prefix.len() + slice.len());
    (format!("{prefix}{slice}{suffix}"), rel_s..rel_e)
}
