use std::path::{Path, PathBuf};

/// Scored candidate returned by `Ctrl + P` Multi-Project Fuzzy File Finder.
#[derive(Clone, Debug)]
pub struct FuzzyMatch {
    pub path: PathBuf,
    pub display_rel: String,
    pub score: i32,
}

/// Scores and ranks files across multiple mounted projects against `query` in `< 0.5ms`.
pub fn fuzzy_match_multi_projects(
    project_count: usize,
    entries: &[(PathBuf, String, PathBuf)],
    query: &str,
    limit: usize,
) -> Vec<FuzzyMatch> {
    let q = query.trim().to_ascii_lowercase();
    let multi = project_count > 1;
    let mut results = Vec::new();

    if q.is_empty() {
        for (root, proj_name, p) in entries.iter().take(limit) {
            results.push(FuzzyMatch {
                path: p.clone(),
                display_rel: format_project_rel(root, proj_name, p, multi),
                score: 0,
            });
        }
        return results;
    }

    for (root, proj_name, p) in entries {
        let rel = format_project_rel(root, proj_name, p, multi);
        if let Some(score) = score_path(&q, &rel) {
            results.push(FuzzyMatch {
                path: p.clone(),
                display_rel: rel,
                score,
            });
        }
    }

    results.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.display_rel.len().cmp(&b.display_rel.len()))
            .then_with(|| a.display_rel.cmp(&b.display_rel))
    });
    results.truncate(limit);
    results
}

/// Single-project convenience wrapper preserved for tests.
pub fn fuzzy_match_files(
    root: Option<&Path>,
    files: &[PathBuf],
    query: &str,
    limit: usize,
) -> Vec<FuzzyMatch> {
    let r = root.unwrap_or_else(|| Path::new(""));
    let pname = r
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("project")
        .to_string();
    let tuples: Vec<(PathBuf, String, PathBuf)> = files
        .iter()
        .map(|f| (r.to_path_buf(), pname.clone(), f.clone()))
        .collect();
    fuzzy_match_multi_projects(1, &tuples, query, limit)
}

fn format_project_rel(root: &Path, proj_name: &str, path: &Path, show_project: bool) -> String {
    let rel = path
        .strip_prefix(root)
        .map_or_else(|_| path.to_string_lossy().into_owned(), |s| s.to_string_lossy().into_owned());
    if show_project {
        format!("{proj_name} / {rel}")
    } else {
        rel
    }
}

fn score_path(query_lower: &str, rel_path: &str) -> Option<i32> {
    let hay_lower = rel_path.to_ascii_lowercase();
    let file_name_lower = rel_path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(rel_path)
        .trim()
        .to_ascii_lowercase();

    if file_name_lower == query_lower {
        return Some(1000);
    }
    if file_name_lower.starts_with(query_lower) {
        return Some(800 - file_name_lower.len() as i32);
    }
    if let Some(pos) = file_name_lower.find(query_lower) {
        return Some(600 - (pos as i32) * 4 - file_name_lower.len() as i32);
    }
    if let Some(pos) = hay_lower.find(query_lower) {
        return Some(400 - (pos as i32) * 2);
    }

    let q_bytes = query_lower.as_bytes();
    let h_bytes = hay_lower.as_bytes();
    let mut qi = 0usize;
    let mut score = 100i32;
    let mut last_match_idx: Option<usize> = None;

    for (hi, &hb) in h_bytes.iter().enumerate() {
        if qi < q_bytes.len() && hb == q_bytes[qi] {
            if hi == 0 || matches!(h_bytes[hi - 1], b'/' | b'\\' | b'_' | b'-' | b'.' | b' ') {
                score += 25;
            }
            if let Some(prev) = last_match_idx
                && prev + 1 == hi
            {
                score += 18;
            }
            last_match_idx = Some(hi);
            qi += 1;
        }
    }

    if qi == q_bytes.len() {
        Some(score - (rel_path.len() as i32))
    } else {
        None
    }
}
