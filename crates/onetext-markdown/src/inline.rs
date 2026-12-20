//! Recursive inline Markdown parser supporting nested emphasis, multi-backtick code spans,
//! backslash escapes, inline HTML (`<br>`, `<code>`, `<b>`, `<i>`, `<s>`, `<mark>`), autolinks,
//! inline images, `==highlight==`, intraword-safe `_italic_`, and readable `$LaTeX$` math.

use std::ops::Range;

/// Composable inline typographic style applied to a visible span of a Markdown line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InlineStyle {
    pub bold: bool,
    pub italic: bool,
    pub strikethrough: bool,
    pub code: bool,
    pub math: bool,
    pub highlight: bool,
    pub hard_break: bool,
    pub link_url: Option<String>,
}

impl InlineStyle {
    #[inline]
    pub fn normal() -> Self {
        Self::default()
    }

    #[inline]
    pub fn is_plain(&self) -> bool {
        !self.bold
            && !self.italic
            && !self.strikethrough
            && !self.code
            && !self.math
            && !self.highlight
            && !self.hard_break
            && self.link_url.is_none()
    }

    #[inline]
    pub fn has_pill(&self) -> bool {
        self.code || self.math || self.highlight
    }
}

/// Visible text segment within a single Markdown line mapped directly to its underlying byte range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineRun {
    /// Byte range relative to the start of the full raw line (`0..line.len()`).
    pub line_byte_range: Range<usize>,
    pub style: InlineStyle,
    /// Optional rendered text override (e.g. prettified inline LaTeX `$...$` or inline image label)
    /// while `line_byte_range` stays pinned to exact raw bytes in the line for selection & cursor mapping.
    pub display_override: Option<String>,
}

impl InlineRun {
    #[inline]
    pub fn visible_text<'a>(&'a self, line: &'a str) -> &'a str {
        if let Some(ref ov) = self.display_override {
            ov.as_str()
        } else {
            let s = self.line_byte_range.start.min(line.len());
            let e = self.line_byte_range.end.min(line.len()).max(s);
            if line.is_char_boundary(s) && line.is_char_boundary(e) {
                &line[s..e]
            } else {
                ""
            }
        }
    }
}

/// Parses inline Markdown spans within `line[content_start..]` while hiding syntax delimiters
/// in Default Feishu/Typora Live Mode.
///
/// When `reveal_raw` is `true` (Raw mode or active-line reveal), returns a single unhidden run.
pub fn parse_inline_runs(line: &str, content_start: usize, reveal_raw: bool) -> Vec<InlineRun> {
    let mut start = content_start.min(line.len());
    while start > 0 && !line.is_char_boundary(start) {
        start -= 1;
    }
    if reveal_raw || start >= line.len() {
        return if start < line.len() {
            vec![InlineRun {
                line_byte_range: start..line.len(),
                style: InlineStyle::normal(),
                display_override: None,
            }]
        } else {
            Vec::new()
        };
    }

    let mut runs = Vec::with_capacity(8);
    parse_inline_recursive(line, start..line.len(), &InlineStyle::normal(), &mut runs);
    runs
}

fn flush_plain(runs: &mut Vec<InlineRun>, ns: usize, ne: usize, inherited: &InlineStyle) {
    if ns < ne {
        runs.push(InlineRun {
            line_byte_range: ns..ne,
            style: inherited.clone(),
            display_override: None,
        });
    }
}

fn is_escapable_punct(b: u8) -> bool {
    matches!(
        b,
        b'\\'
            | b'`'
            | b'*'
            | b'_'
            | b'{'
            | b'}'
            | b'['
            | b']'
            | b'('
            | b')'
            | b'#'
            | b'+'
            | b'-'
            | b'.'
            | b'!'
            | b'|'
            | b'~'
            | b'$'
            | b'='
            | b'<'
            | b'>'
    )
}

fn find_exact_backticks(bytes: &[u8], from: usize, count: usize) -> Option<usize> {
    let len = bytes.len();
    let mut p = from;
    while p < len {
        if bytes[p] == b'`' {
            let run_start = p;
            while p < len && bytes[p] == b'`' {
                p += 1;
            }
            if p - run_start == count {
                return Some(run_start);
            }
        } else {
            p += 1;
        }
    }
    None
}

fn find_closing_delim_bytes(
    bytes: &[u8],
    from: usize,
    delim: &[u8],
    require_non_space_before: bool,
    intraword_safe: bool,
) -> Option<usize> {
    let dlen = delim.len();
    if from + dlen > bytes.len() {
        return None;
    }
    let mut p = from;
    while p + dlen <= bytes.len() {
        if bytes[p] == b'\\' && p + 1 < bytes.len() {
            p += 2;
            continue;
        }
        // Skip inline code spans when searching for matching emphasis delimiter
        if bytes[p] == b'`' {
            let mut ticks = 0usize;
            let t_start = p;
            while p < bytes.len() && bytes[p] == b'`' {
                ticks += 1;
                p += 1;
            }
            if let Some(close) = find_exact_backticks(bytes, p, ticks) {
                p = close + ticks;
                continue;
            }
            p = t_start + ticks;
            continue;
        }
        if &bytes[p..p + dlen] == delim {
            let before_ok = !require_non_space_before || (p > from && bytes[p - 1] != b' ');
            let after_ok = !intraword_safe
                || p + dlen >= bytes.len()
                || !bytes[p + dlen].is_ascii_alphanumeric();
            // Avoid matching `***` as closing `**` when scanning for single `*` or double `**`
            let exact_ok = if dlen == 1 {
                let prev_same = p > from && bytes[p - 1] == delim[0];
                let next_same = p + 1 < bytes.len() && bytes[p + 1] == delim[0];
                !prev_same && !next_same
            } else {
                true
            };
            if before_ok && after_ok && exact_ok && p > from {
                return Some(p);
            }
        }
        p += 1;
    }
    None
}

fn find_balanced_paren_close(bytes: &[u8], open_after: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut p = open_after;
    while p < bytes.len() {
        match bytes[p] {
            b'\\' => p += 2,
            b'(' => {
                depth += 1;
                p += 1;
            }
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(p);
                }
                p += 1;
            }
            _ => p += 1,
        }
    }
    None
}

fn match_html_tag_pair(
    line: &str,
    start: usize,
    end: usize,
    tag_name: &str,
) -> Option<(usize, usize, usize)> {
    let slice = &line[start..end];
    let lower_prefix_len = 1 + tag_name.len();
    if slice.len() < lower_prefix_len + 1 || !slice.starts_with('<') {
        return None;
    }
    if !slice.as_bytes()[1..lower_prefix_len].eq_ignore_ascii_case(tag_name.as_bytes()) {
        return None;
    }
    let after_name = slice.as_bytes()[lower_prefix_len];
    if after_name != b'>' && !after_name.is_ascii_whitespace() {
        return None;
    }
    let open_end_rel = slice.find('>')?;
    let inner_start = start + open_end_rel + 1;
    let close_pat = format!("</{tag_name}>");
    let rest = &line[inner_start..end];
    // Case-insensitive search for closing tag
    let rest_bytes = rest.as_bytes();
    let pat_bytes = close_pat.as_bytes();
    if rest_bytes.len() < pat_bytes.len() {
        return None;
    }
    for off in 0..=(rest_bytes.len() - pat_bytes.len()) {
        if rest_bytes[off..off + pat_bytes.len()].eq_ignore_ascii_case(pat_bytes) {
            let inner_end = inner_start + off;
            let after_close = inner_end + pat_bytes.len();
            return Some((inner_start, inner_end, after_close));
        }
    }
    None
}

fn match_br_tag(slice: &str) -> Option<usize> {
    let bytes = slice.as_bytes();
    if bytes.len() < 4 || bytes[0] != b'<' {
        return None;
    }
    if !bytes[1..3].eq_ignore_ascii_case(b"br") {
        return None;
    }
    let mut p = 3usize;
    while p < bytes.len() && bytes[p].is_ascii_whitespace() {
        p += 1;
    }
    if p < bytes.len() && bytes[p] == b'/' {
        p += 1;
        while p < bytes.len() && bytes[p].is_ascii_whitespace() {
            p += 1;
        }
    }
    if p < bytes.len() && bytes[p] == b'>' {
        Some(p + 1)
    } else {
        None
    }
}

fn parse_inline_recursive(
    line: &str,
    range: Range<usize>,
    inherited: &InlineStyle,
    runs: &mut Vec<InlineRun>,
) {
    let bytes = line.as_bytes();
    let end = range.end.min(bytes.len());
    let mut i = range.start.min(end);
    let mut normal_start = i;

    while i < end {
        let b = bytes[i];

        // 1. Backslash escape `\*`, `\|`, `` \` ``, `\$`, etc.
        if b == b'\\' && i + 1 < end && is_escapable_punct(bytes[i + 1]) {
            flush_plain(runs, normal_start, i, inherited);
            runs.push(InlineRun {
                line_byte_range: (i + 1)..(i + 2),
                style: inherited.clone(),
                display_override: None,
            });
            i += 2;
            normal_start = i;
            continue;
        }

        // 2. Multi-backtick inline code span `` `code` `` or `` ``a ` b`` ``
        if b == b'`' {
            let mut ticks = 0usize;
            while i + ticks < end && bytes[i + ticks] == b'`' {
                ticks += 1;
            }
            if let Some(close) = find_exact_backticks(&bytes[..end], i + ticks, ticks) {
                let mut inner_s = i + ticks;
                let mut inner_e = close;
                if inner_e > inner_s {
                    // CommonMark single-space trim if enclosed by spaces and contains non-space
                    if inner_e - inner_s >= 2
                        && bytes[inner_s] == b' '
                        && bytes[inner_e - 1] == b' '
                        && bytes[inner_s..inner_e].iter().any(|&c| c != b' ')
                    {
                        inner_s += 1;
                        inner_e -= 1;
                    }
                    flush_plain(runs, normal_start, i, inherited);
                    let mut st = inherited.clone();
                    st.code = true;
                    runs.push(InlineRun {
                        line_byte_range: inner_s..inner_e,
                        style: st,
                        display_override: None,
                    });
                    i = close + ticks;
                    normal_start = i;
                    continue;
                }
            }
            i += ticks;
            continue;
        }

        // 3. Inline HTML tags (`<br>`, `<code>`, `<b>`, `<strong>`, `<i>`, `<em>`, `<s>`, `<del>`, `<mark>`) & autolinks
        if b == b'<' {
            let slice = &line[i..end];
            if let Some(br_len) = match_br_tag(slice) {
                flush_plain(runs, normal_start, i, inherited);
                let mut st = inherited.clone();
                st.hard_break = true;
                runs.push(InlineRun {
                    line_byte_range: i..(i + br_len),
                    style: st,
                    display_override: Some(String::new()),
                });
                i += br_len;
                normal_start = i;
                continue;
            }

            // Autolink `<https://...>` or `<http://...>`
            if (slice.starts_with("<https://") || slice.starts_with("<http://"))
                && let Some(gt_rel) = slice.find('>')
            {
                let url = &slice[1..gt_rel];
                if !url.bytes().any(|c| c.is_ascii_whitespace()) {
                    flush_plain(runs, normal_start, i, inherited);
                    let mut st = inherited.clone();
                    st.link_url = Some(url.to_string());
                    runs.push(InlineRun {
                        line_byte_range: (i + 1)..(i + gt_rel),
                        style: st,
                        display_override: None,
                    });
                    i += gt_rel + 1;
                    normal_start = i;
                    continue;
                }
            }

            // Styled HTML pairs
            let mut matched_html = false;
            for (tag, kind) in [
                ("code", 0u8),
                ("strong", 1),
                ("b", 1),
                ("em", 2),
                ("i", 2),
                ("del", 3),
                ("s", 3),
                ("mark", 4),
            ] {
                if let Some((ins, ine, after)) = match_html_tag_pair(line, i, end, tag) {
                    flush_plain(runs, normal_start, i, inherited);
                    let mut st = inherited.clone();
                    match kind {
                        0 => st.code = true,
                        1 => st.bold = true,
                        2 => st.italic = true,
                        3 => st.strikethrough = true,
                        _ => st.highlight = true,
                    }
                    if kind == 0 {
                        runs.push(InlineRun {
                            line_byte_range: ins..ine,
                            style: st,
                            display_override: None,
                        });
                    } else {
                        parse_inline_recursive(line, ins..ine, &st, runs);
                    }
                    i = after;
                    normal_start = i;
                    matched_html = true;
                    break;
                }
            }
            if matched_html {
                continue;
            }
        }

        // 4. Inline LaTeX math `$...$` (ignore `$100 and $200` / `$$`)
        if b == b'$' && i + 2 < end && bytes[i + 1] != b' ' && bytes[i + 1] != b'$' {
            let mut p = i + 1;
            let mut close_opt = None;
            while p < end {
                if bytes[p] == b'\\' && p + 1 < end {
                    p += 2;
                    continue;
                }
                if bytes[p] == b'$'
                    && p > i + 1
                    && bytes[p - 1] != b' '
                    && (p + 1 >= end || !bytes[p + 1].is_ascii_digit())
                {
                    close_opt = Some(p);
                    break;
                }
                p += 1;
            }
            if let Some(close) = close_opt {
                let raw_inner = &line[(i + 1)..close];
                let pretty = format_latex_readable(raw_inner);
                flush_plain(runs, normal_start, i, inherited);
                let mut st = inherited.clone();
                st.math = true;
                runs.push(InlineRun {
                    line_byte_range: (i + 1)..close,
                    style: st,
                    display_override: Some(pretty),
                });
                i = close + 1;
                normal_start = i;
                continue;
            }
        }

        // 5. Inline Image `![alt](url)`
        if b == b'!'
            && i + 4 < end
            && bytes[i + 1] == b'['
            && let Some(rel_rb) = memchr::memchr(b']', &bytes[i + 2..end])
        {
            let rb = i + 2 + rel_rb;
            if rb + 1 < end
                && bytes[rb + 1] == b'('
                && let Some(rp) = find_balanced_paren_close(&bytes[..end], rb + 2)
            {
                let alt = &line[(i + 2)..rb];
                let url = line[(rb + 2)..rp].trim();
                let label = if alt.is_empty() { url } else { alt };
                flush_plain(runs, normal_start, i, inherited);
                let mut st = inherited.clone();
                st.link_url = Some(url.to_string());
                runs.push(InlineRun {
                    line_byte_range: (i + 2)..rb,
                    style: st,
                    display_override: Some(format!("[img: {label}]")),
                });
                i = rp + 1;
                normal_start = i;
                continue;
            }
        }

        // 6. Inline Link `[label](url)` (recursively parses `label`!)
        if b == b'[' && let Some(rel_rb) = find_link_label_close(&bytes[..end], i + 1) {
            let rb = rel_rb;
            if rb + 1 < end
                && bytes[rb + 1] == b'('
                && let Some(rp) = find_balanced_paren_close(&bytes[..end], rb + 2)
                && rb > i + 1
            {
                flush_plain(runs, normal_start, i, inherited);
                let url = line[(rb + 2)..rp].trim().to_string();
                let mut st = inherited.clone();
                st.link_url = Some(url);
                parse_inline_recursive(line, (i + 1)..rb, &st, runs);
                i = rp + 1;
                normal_start = i;
                continue;
            }
        }

        // 7. Bold+Italic `***...***` or `___...___`
        if i + 6 <= end && (&bytes[i..i + 3] == b"***" || &bytes[i..i + 3] == b"___") {
            let delim = &bytes[i..i + 3];
            let intraword = delim[0] == b'_';
            let prev_ok = !intraword || i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            if prev_ok
                && bytes[i + 3] != b' '
                && let Some(close) =
                    find_closing_delim_bytes(&bytes[..end], i + 3, delim, true, intraword)
            {
                flush_plain(runs, normal_start, i, inherited);
                let mut st = inherited.clone();
                st.bold = true;
                st.italic = true;
                parse_inline_recursive(line, (i + 3)..close, &st, runs);
                i = close + 3;
                normal_start = i;
                continue;
            }
        }

        // 8. Bold `**...**` or `__...__`
        if i + 4 <= end && (&bytes[i..i + 2] == b"**" || &bytes[i..i + 2] == b"__") {
            let delim = &bytes[i..i + 2];
            let intraword = delim[0] == b'_';
            let prev_ok = !intraword || i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            if prev_ok
                && bytes[i + 2] != b' '
                && let Some(close) =
                    find_closing_delim_bytes(&bytes[..end], i + 2, delim, true, intraword)
            {
                flush_plain(runs, normal_start, i, inherited);
                let mut st = inherited.clone();
                st.bold = true;
                parse_inline_recursive(line, (i + 2)..close, &st, runs);
                i = close + 2;
                normal_start = i;
                continue;
            }
        }

        // 9. Strikethrough `~~...~~`
        if i + 4 <= end
            && &bytes[i..i + 2] == b"~~"
            && bytes[i + 2] != b' '
            && let Some(close) = find_closing_delim_bytes(&bytes[..end], i + 2, b"~~", true, false)
        {
            flush_plain(runs, normal_start, i, inherited);
            let mut st = inherited.clone();
            st.strikethrough = true;
            parse_inline_recursive(line, (i + 2)..close, &st, runs);
            i = close + 2;
            normal_start = i;
            continue;
        }

        // 10. Highlight `==...==`
        if i + 4 <= end
            && &bytes[i..i + 2] == b"=="
            && bytes[i + 2] != b' '
            && let Some(close) = find_closing_delim_bytes(&bytes[..end], i + 2, b"==", true, false)
        {
            flush_plain(runs, normal_start, i, inherited);
            let mut st = inherited.clone();
            st.highlight = true;
            parse_inline_recursive(line, (i + 2)..close, &st, runs);
            i = close + 2;
            normal_start = i;
            continue;
        }

        // 11. Italic `*...*` or `_..._` (intraword-safe for `_` so `foo_bar_baz` stays untouched)
        if (b == b'*' || b == b'_') && i + 2 < end && bytes[i + 1] != b' ' && bytes[i + 1] != b {
            let intraword = b == b'_';
            let prev_ok = !intraword || i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            let delim = [b];
            if prev_ok
                && let Some(close) =
                    find_closing_delim_bytes(&bytes[..end], i + 1, &delim, true, intraword)
            {
                flush_plain(runs, normal_start, i, inherited);
                let mut st = inherited.clone();
                st.italic = true;
                parse_inline_recursive(line, (i + 1)..close, &st, runs);
                i = close + 1;
                normal_start = i;
                continue;
            }
        }

        let step = line[i..end].chars().next().map_or(1, char::len_utf8);
        i += step;
    }

    flush_plain(runs, normal_start, end, inherited);
}

fn find_link_label_close(bytes: &[u8], from: usize) -> Option<usize> {
    let mut p = from;
    let mut depth = 1usize;
    while p < bytes.len() {
        match bytes[p] {
            b'\\' => p += 2,
            b'`' => {
                let mut ticks = 0usize;
                while p < bytes.len() && bytes[p] == b'`' {
                    ticks += 1;
                    p += 1;
                }
                if let Some(close) = find_exact_backticks(bytes, p, ticks) {
                    p = close + ticks;
                }
            }
            b'[' => {
                depth += 1;
                p += 1;
            }
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(p);
                }
                p += 1;
            }
            _ => p += 1,
        }
    }
    None
}

/// Converts common AI-emitted LaTeX expressions into clean, readable Unicode text.
pub fn format_latex_readable(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0usize;

    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' {
            i += 1;
            if i >= chars.len() {
                break;
            }
            if !chars[i].is_ascii_alphabetic() {
                match chars[i] {
                    ',' | ';' | ':' | '!' => out.push(' '),
                    ' ' => out.push(' '),
                    '_' => out.push('_'),
                    other => out.push(other),
                }
                i += 1;
                continue;
            }
            let cmd_start = i;
            while i < chars.len() && chars[i].is_ascii_alphabetic() {
                i += 1;
            }
            let cmd: String = chars[cmd_start..i].iter().collect();

            match cmd.as_str() {
                "left" | "right" | "big" | "Big" | "displaystyle" => continue,
                "text" | "mathrm" | "mathbf" | "mathit" | "operatorname" | "mathsf" | "mathtt"
                | "mathbb" => {
                    skip_ws_chars(&chars, &mut i);
                    if let Some(inner) = read_braced_group(&chars, &mut i) {
                        out.push_str(&format_latex_readable(&inner));
                    }
                    continue;
                }
                "frac" | "dfrac" | "tfrac" => {
                    skip_ws_chars(&chars, &mut i);
                    let num = read_braced_group(&chars, &mut i)
                        .map(|s| format_latex_readable(&s))
                        .unwrap_or_default();
                    skip_ws_chars(&chars, &mut i);
                    let den = read_braced_group(&chars, &mut i)
                        .map(|s| format_latex_readable(&s))
                        .unwrap_or_default();
                    let wrap = |s: &str| {
                        if s.len() <= 2 && !s.contains(' ') {
                            s.to_string()
                        } else {
                            format!("({s})")
                        }
                    };
                    out.push_str(&format!("{}/{}", wrap(&num), wrap(&den)));
                    continue;
                }
                "sqrt" => {
                    out.push('√');
                    skip_ws_chars(&chars, &mut i);
                    if let Some(inner) = read_braced_group(&chars, &mut i) {
                        let f = format_latex_readable(&inner);
                        if f.len() <= 2 && !f.contains(' ') {
                            out.push_str(&f);
                        } else {
                            out.push('(');
                            out.push_str(&f);
                            out.push(')');
                        }
                    }
                    continue;
                }
                "times" => out.push('×'),
                "cdot" => out.push('·'),
                "div" => out.push('÷'),
                "pm" => out.push('±'),
                "mp" => out.push('∓'),
                "le" | "leq" => out.push('≤'),
                "ge" | "geq" => out.push('≥'),
                "neq" | "ne" => out.push('≠'),
                "approx" => out.push('≈'),
                "equiv" => out.push('≡'),
                "sim" => out.push('~'),
                "to" | "rightarrow" => out.push('→'),
                "leftarrow" => out.push('←'),
                "leftrightarrow" => out.push('↔'),
                "Rightarrow" | "implies" => out.push('⇒'),
                "Leftarrow" => out.push('⇐'),
                "Leftrightarrow" | "iff" => out.push('⇔'),
                "infty" => out.push('∞'),
                "sum" => out.push('∑'),
                "prod" => out.push('∏'),
                "int" => out.push('∫'),
                "partial" => out.push('∂'),
                "nabla" => out.push('∇'),
                "in" => out.push('∈'),
                "notin" => out.push('∉'),
                "subset" => out.push('⊂'),
                "subseteq" => out.push('⊆'),
                "cup" => out.push('∪'),
                "cap" => out.push('∩'),
                "emptyset" | "varnothing" => out.push('∅'),
                "forall" => out.push('∀'),
                "exists" => out.push('∃'),
                "dots" | "ldots" | "cdots" => out.push('…'),
                "alpha" => out.push('α'),
                "beta" => out.push('β'),
                "gamma" => out.push('γ'),
                "delta" => out.push('δ'),
                "epsilon" | "varepsilon" => out.push('ε'),
                "zeta" => out.push('ζ'),
                "eta" => out.push('η'),
                "theta" => out.push('θ'),
                "kappa" => out.push('κ'),
                "lambda" => out.push('λ'),
                "mu" => out.push('μ'),
                "nu" => out.push('ν'),
                "xi" => out.push('ξ'),
                "pi" => out.push('π'),
                "rho" => out.push('ρ'),
                "sigma" => out.push('σ'),
                "tau" => out.push('τ'),
                "phi" | "varphi" => out.push('φ'),
                "chi" => out.push('χ'),
                "psi" => out.push('ψ'),
                "omega" => out.push('ω'),
                "Gamma" => out.push('Γ'),
                "Delta" => out.push('Δ'),
                "Theta" => out.push('Θ'),
                "Lambda" => out.push('Λ'),
                "Sigma" => out.push('Σ'),
                "Phi" => out.push('Φ'),
                "Omega" => out.push('Ω'),
                "Pi" => out.push('Π'),
                "quad" | "qquad" => out.push_str("  "),
                other => out.push_str(other),
            }
            continue;
        }
        if ch == '{' || ch == '}' {
            i += 1;
            continue;
        }
        out.push(ch);
        i += 1;
    }

    out.trim().to_string()
}

fn skip_ws_chars(chars: &[char], i: &mut usize) {
    while *i < chars.len() && chars[*i].is_whitespace() {
        *i += 1;
    }
}

fn read_braced_group(chars: &[char], i: &mut usize) -> Option<String> {
    if *i >= chars.len() || chars[*i] != '{' {
        return None;
    }
    *i += 1;
    let start = *i;
    let mut depth = 1usize;
    while *i < chars.len() {
        match chars[*i] {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    let s: String = chars[start..*i].iter().collect();
                    *i += 1;
                    return Some(s);
                }
            }
            _ => {}
        }
        *i += 1;
    }
    None
}
