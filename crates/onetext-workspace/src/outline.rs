//! Live Document Outline Extractor (`onetext.outline`):
//! - Markdown (`.md`): Instant `O(blocks)` heading hierarchy (`H1..H6`) from [`MarkdownDocument`]
//!   (never confused by `#` comments inside fenced code blocks).
//! - Code (`.rs`, `.java`, `.py`, `.ts`, `.js`, `.go`, `.c`, `.cpp`, `.toml`): Fast structural symbol
//!   scanner (`fn`, `struct`, `enum`, `trait`, `impl`, `class`, `interface`, `def`, `[section]`).

use onetext_markdown::MdBlockKind;
use onetext_syntax::LanguageId;

use crate::document::Document;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutlineItem {
    /// Visual nesting level (`1..=6`).
    pub level: u8,
    pub badge: &'static str,
    pub title: String,
    /// 0-based line index in the document buffer.
    pub row: u32,
    /// Byte offset to jump the cursor to when clicked.
    pub byte_offset: usize,
}

/// Returns the index of the outline item currently containing `cursor_row`.
pub fn active_outline_index(items: &[OutlineItem], cursor_row: u32) -> Option<usize> {
    if items.is_empty() {
        return None;
    }
    let upper = items.partition_point(|it| it.row <= cursor_row);
    Some(upper.saturating_sub(1))
}

/// Extracts a navigable hierarchical outline from `doc`.
pub fn extract_document_outline(doc: &Document) -> Vec<OutlineItem> {
    if !doc.is_text_editable() {
        return Vec::new();
    }

    if doc.is_markdown()
        && let Some(ref md) = doc.markdown
    {
        let mut out = Vec::new();
        let mut line_buf = String::new();
        for block in md.blocks() {
            if let MdBlockKind::Heading {
                level,
                content_byte_offset,
            } = block.kind
            {
                let row = block.row_range.start;
                let line_start = doc.buffer.line_range(row).start;
                doc.buffer.write_line(row, &mut line_buf);
                let rel = content_byte_offset
                    .saturating_sub(line_start)
                    .min(line_buf.len());
                let raw_title = line_buf[rel..].trim().trim_end_matches('#').trim();
                let clean_title = strip_markdown_inline_markers(raw_title);
                if clean_title.is_empty() {
                    continue;
                }
                let badge = match level {
                    1 => "H1",
                    2 => "H2",
                    3 => "H3",
                    4 => "H4",
                    5 => "H5",
                    _ => "H6",
                };
                out.push(OutlineItem {
                    level: level.clamp(1, 6),
                    badge,
                    title: clean_title,
                    row,
                    byte_offset: content_byte_offset,
                });
            }
        }
        return out;
    }

    extract_code_outline(doc)
}

fn strip_markdown_inline_markers(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if !matches!(ch, '*' | '`' | '~') {
            out.push(ch);
        }
    }
    out.trim().to_string()
}

fn extract_code_outline(doc: &Document) -> Vec<OutlineItem> {
    let lang = doc.syntax.language();
    let total_lines = doc.buffer.line_count();
    let max_scan = total_lines.min(12_000);
    let mut out = Vec::new();
    let mut line_buf = String::new();

    for row in 0..max_scan {
        doc.buffer.write_line(row, &mut line_buf);
        let trimmed = line_buf.trim_start();
        if trimmed.is_empty()
            || trimmed.starts_with("//")
            || trimmed.starts_with("/*")
            || trimmed.starts_with('*')
        {
            continue;
        }
        let indent_bytes = line_buf.len() - trimmed.len();
        let nest_level = if indent_bytes >= 2 { 2 } else { 1 };

        if lang == LanguageId::Toml {
            if trimmed.starts_with('[')
                && let Some(end) = trimmed.find(']')
            {
                let sec = trimmed[..=end].trim();
                let level = if sec.starts_with("[[") { 2 } else { 1 };
                out.push(OutlineItem {
                    level,
                    badge: "sec",
                    title: sec.to_string(),
                    row,
                    byte_offset: doc.buffer.line_range(row).start + indent_bytes,
                });
            }
            continue;
        }

        if trimmed.starts_with('#') {
            continue;
        }

        if let Some((badge, name)) = classify_code_symbol_line(trimmed) {
            out.push(OutlineItem {
                level: nest_level,
                badge,
                title: name,
                row,
                byte_offset: doc.buffer.line_range(row).start + indent_bytes,
            });
            if out.len() >= 300 {
                break;
            }
        }
    }

    out
}

fn classify_code_symbol_line(trimmed: &str) -> Option<(&'static str, String)> {
    // Strip common visibility / modifier prefixes (`pub`, `pub(crate)`, `async`, `const`, `unsafe`, `export`, `default`, `static`, `public`, `private`, `protected`, `final`, `abstract`)
    let mut rest = trimmed;
    loop {
        let prev = rest;
        if let Some(after_pub) = rest.strip_prefix("pub") {
            if after_pub.starts_with('(')
                && let Some(close_idx) = after_pub.find(')')
            {
                rest = after_pub[close_idx + 1..].trim_start();
                continue;
            } else if after_pub.starts_with(char::is_whitespace) {
                rest = after_pub.trim_start();
                continue;
            }
        }
        for kw in [
            "export ",
            "default ",
            "public ",
            "private ",
            "protected ",
            "static ",
            "final ",
            "abstract ",
            "async ",
            "unsafe ",
            "const ",
        ] {
            if let Some(after) = rest.strip_prefix(kw) {
                rest = after.trim_start();
            }
        }
        if rest == prev {
            break;
        }
    }

    let patterns: &[(&str, &'static str)] = &[
        ("fn ", "fn"),
        ("def ", "def"),
        ("function ", "fn"),
        ("func ", "fn"),
        ("struct ", "struct"),
        ("enum ", "enum"),
        ("trait ", "trait"),
        ("impl ", "impl"),
        ("impl<", "impl"),
        ("mod ", "mod"),
        ("class ", "class"),
        ("interface ", "iface"),
        ("type ", "type"),
    ];

    for &(prefix, badge) in patterns {
        if let Some(after) = rest.strip_prefix(prefix) {
            let body = if prefix == "impl<" {
                // Skip `<T>` generic header on `impl<T> Foo for Bar`
                if let Some(gt) = after.find('>') {
                    after[gt + 1..].trim_start()
                } else {
                    after
                }
            } else {
                after.trim_start()
            };
            let end = body
                .find(['(', '{', ':', ';', '<', '='])
                .unwrap_or(body.len());
            let clean = body[..end].trim();
            if !clean.is_empty() {
                return Some((badge, clean.to_string()));
            }
        }
    }
    None
}
