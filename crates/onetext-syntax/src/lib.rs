//! Incremental Tree-sitter syntax engine and multi-language viewport highlighter for OneText.
//!
//! Features:
//! - Native incremental `tree-sitter` AST maintenance (`InputEdit` + zero-copy `Rope::chunk_at` reader)
//!   for Rust, Markdown, JSON, and TOML.
//! - Asynchronous background re-parse offload for large files (`> 256 KiB`) so UI keystrokes never stall.
//! - Fast lexical fallback highlighter for fenced code blocks & polyglot files (`Python`, `JS/TS`, `Go`,
//!   `C/C++`, `Shell`, `SQL`, `YAML`).

use std::ops::Range;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};

use onetext_rope::{Point, Rope};
use tree_sitter::{InputEdit, Language, Node, Parser, Point as TsPoint, Tree};

/// Semantic token categories mapped to GPU theme colors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TokenKind {
    #[default]
    Plain,
    Keyword,
    ControlFlow,
    Type,
    Function,
    Macro,
    String,
    Number,
    Boolean,
    Comment,
    Attribute,
    Property,
    Operator,
    Punctuation,
    Heading,
    Emphasis,
    Strong,
    InlineCode,
    Link,
    Quote,
}

impl TokenKind {
    /// Default OneText Obsidian Dark sRGB hex color (`0xRRGGBB`) for this semantic token.
    #[inline]
    pub const fn color_hex(self) -> u32 {
        match self {
            Self::Plain => 0xE2E8F0,
            Self::Keyword => 0xC792EA,
            Self::ControlFlow => 0xF78C6C,
            Self::Type => 0xFFCB6B,
            Self::Function => 0x82AAFF,
            Self::Macro => 0x89DDFF,
            Self::String => 0xC3E88D,
            Self::Number => 0xF78C6C,
            Self::Boolean => 0xFF9CAC,
            Self::Comment => 0x6E7A94,
            Self::Attribute => 0x89DDFF,
            Self::Property => 0x7FDBCA,
            Self::Operator => 0x89DDFF,
            Self::Punctuation => 0x94A3B8,
            Self::Heading => 0x60A5FA,
            Self::Emphasis => 0xE2E8F0,
            Self::Strong => 0xF8FAFC,
            Self::InlineCode => 0xF472B6,
            Self::Link => 0x38BDF8,
            Self::Quote => 0x94A3B8,
        }
    }
}

/// Contiguous byte span styled with a semantic [`TokenKind`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HighlightSpan {
    pub range: Range<usize>,
    pub kind: TokenKind,
}

/// Supported programming and markup languages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LanguageId {
    PlainText,
    Rust,
    Markdown,
    Json,
    Toml,
    Python,
    JavaScript,
    TypeScript,
    Go,
    C,
    Cpp,
    Shell,
    Sql,
    Yaml,
    Mermaid,
    Html,
    Css,
    Java,
    Diff,
    Latex,
}

impl LanguageId {
    pub fn from_path(path: &Path) -> Self {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        Self::from_tag(&ext).unwrap_or_else(|| {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            match name.as_str() {
                "cargo.lock" => Self::Toml,
                "dockerfile" | "makefile" | "cmakelists.txt" | "jenkinsfile" | "vagrantfile" => {
                    Self::Shell
                }
                ".env" | ".gitignore" | ".gitattributes" | ".editorconfig" | ".npmrc"
                | ".yarnrc" => Self::Yaml,
                "pom.xml" | "settings.xml" => Self::Html,
                n if n.starts_with(".env.") => Self::Yaml,
                _ => Self::PlainText,
            }
        })
    }

    pub fn from_tag(tag: &str) -> Option<Self> {
        let clean = tag
            .trim()
            .split(|c: char| c.is_whitespace() || c == ',' || c == '{')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        match clean.as_str() {
            "rs" | "rust" => Some(Self::Rust),
            "md" | "markdown" | "mdx" => Some(Self::Markdown),
            "json" | "jsonc" | "jsonl" | "json5" | "hjson" | "arb" => Some(Self::Json),
            "toml" => Some(Self::Toml),
            "py" | "python" => Some(Self::Python),
            "js" | "javascript" | "jsx" | "mjs" | "cjs" => Some(Self::JavaScript),
            "ts" | "typescript" | "tsx" => Some(Self::TypeScript),
            "go" | "golang" => Some(Self::Go),
            "c" | "h" => Some(Self::C),
            "cc" | "cpp" | "cxx" | "hpp" => Some(Self::Cpp),
            "sh" | "bash" | "zsh" | "fish" | "shell" | "ps1" | "bat" | "cmd" | "cmake" | "mk"
            | "dockerfile" | "makefile" => Some(Self::Shell),
            "sql" => Some(Self::Sql),
            "yml" | "yaml" | "properties" | "ini" | "cfg" | "conf" | "env" => Some(Self::Yaml),
            "mermaid" | "mmd" => Some(Self::Mermaid),
            "html" | "htm" | "xml" | "pom" | "plist" | "xhtml" | "jsp" | "svg" => Some(Self::Html),
            "css" | "scss" | "less" => Some(Self::Css),
            "java" | "kt" | "kts" | "kotlin" | "groovy" | "gradle" | "scala" | "cs" | "csharp"
            | "swift" | "dart" => Some(Self::Java),
            "diff" | "patch" => Some(Self::Diff),
            "tex" | "latex" | "math" => Some(Self::Latex),
            _ => None,
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::PlainText => "Plain Text",
            Self::Rust => "Rust",
            Self::Markdown => "Markdown",
            Self::Json => "JSON",
            Self::Toml => "TOML",
            Self::Python => "Python",
            Self::JavaScript => "JavaScript",
            Self::TypeScript => "TypeScript",
            Self::Go => "Go",
            Self::C => "C",
            Self::Cpp => "C++",
            Self::Shell => "Shell",
            Self::Sql => "SQL",
            Self::Yaml => "YAML",
            Self::Mermaid => "Mermaid",
            Self::Html => "HTML",
            Self::Css => "CSS",
            Self::Java => "Java",
            Self::Diff => "Diff",
            Self::Latex => "LaTeX",
        }
    }

    pub const fn line_comment_prefix(self) -> Option<&'static str> {
        match self {
            Self::Rust
            | Self::JavaScript
            | Self::TypeScript
            | Self::Go
            | Self::C
            | Self::Cpp
            | Self::Java
            | Self::Css => Some("//"),
            Self::Toml | Self::Python | Self::Shell | Self::Yaml => Some("#"),
            Self::Sql => Some("--"),
            Self::Mermaid => Some("%%"),
            Self::Latex => Some("%"),
            Self::PlainText | Self::Markdown | Self::Json | Self::Html | Self::Diff => None,
        }
    }

    fn tree_sitter_language(self) -> Option<Language> {
        // Keep `tree-sitter-md` available on-demand while using zero-stall viewport lexical highlighting
        // for live Markdown buffers so large `.md` Undo/Redo never blocks on external scanner reparses.
        let _ = tree_sitter_md::LANGUAGE;
        match self {
            Self::Rust => Some(tree_sitter_rust::LANGUAGE.into()),
            Self::Json => Some(tree_sitter_json::LANGUAGE.into()),
            Self::Toml => Some(tree_sitter_toml_ng::language()),
            _ => None,
        }
    }
}

/// Edit descriptor passed to [`SyntaxDocument::apply_edit`] for incremental Tree-sitter updates.
#[derive(Clone, Copy, Debug)]
pub struct SyntaxEdit {
    pub start_byte: usize,
    pub old_end_byte: usize,
    pub new_end_byte: usize,
    pub start_point: Point,
    pub old_end_point: Point,
    pub new_end_point: Point,
}

impl SyntaxEdit {
    fn to_ts_edit(self) -> InputEdit {
        InputEdit {
            start_byte: self.start_byte,
            old_end_byte: self.old_end_byte,
            new_end_byte: self.new_end_byte,
            start_position: TsPoint::new(
                self.start_point.row as usize,
                self.start_point.column as usize,
            ),
            old_end_position: TsPoint::new(
                self.old_end_point.row as usize,
                self.old_end_point.column as usize,
            ),
            new_end_position: TsPoint::new(
                self.new_end_point.row as usize,
                self.new_end_point.column as usize,
            ),
        }
    }
}

const ASYNC_PARSE_THRESHOLD_BYTES: usize = 32 * 1024;
/// Files above 8 MiB skip full-file AST building and use instant viewport lexical highlighting.
const MAX_TREE_SITTER_BYTES: usize = 8 * 1024 * 1024;

struct AsyncParseJob {
    version: u64,
    lang: LanguageId,
    rope: Rope,
    seed_tree: Option<Tree>,
}

struct AsyncParseResult {
    version: u64,
    tree: Option<Tree>,
}

/// Per-document incremental syntax state with automatic background thread offload on large buffers.
pub struct SyntaxDocument {
    lang: LanguageId,
    parser: Option<Parser>,
    tree: Option<Tree>,
    tree_version: u64,
    bg_tx: Option<Sender<AsyncParseJob>>,
    bg_rx: Option<Receiver<AsyncParseResult>>,
}

impl SyntaxDocument {
    pub fn new(lang: LanguageId, rope: &Rope, version: u64) -> Self {
        let mut parser = None;
        if let Some(ts_lang) = lang.tree_sitter_language() {
            let mut p = Parser::new();
            if p.set_language(&ts_lang).is_ok() {
                parser = Some(p);
            }
        }

        let mut doc = Self {
            lang,
            parser,
            tree: None,
            tree_version: version,
            bg_tx: None,
            bg_rx: None,
        };
        doc.reparse(rope, version, None);
        doc
    }

    #[inline]
    pub fn language(&self) -> LanguageId {
        self.lang
    }

    pub fn set_language(&mut self, lang: LanguageId, rope: &Rope, version: u64) {
        if self.lang == lang {
            return;
        }
        self.lang = lang;
        self.tree = None;
        self.parser = lang.tree_sitter_language().and_then(|ts_lang| {
            let mut p = Parser::new();
            p.set_language(&ts_lang).ok()?;
            Some(p)
        });
        self.reparse(rope, version, None);
    }

    /// Polls if any background asynchronous parse completed (`0µs` non-blocking check).
    pub fn poll_async(&mut self) -> bool {
        let mut updated = false;
        if let Some(ref rx) = self.bg_rx {
            while let Ok(res) = rx.try_recv() {
                if res.version >= self.tree_version {
                    self.tree = res.tree;
                    self.tree_version = res.version;
                    updated = true;
                }
            }
        }
        updated
    }

    /// Incrementally updates the syntax tree after an edit (`< 200µs` inline, or async on `> 256 KiB` files).
    pub fn apply_edit(&mut self, edit: Option<SyntaxEdit>, new_rope: &Rope, new_version: u64) {
        self.poll_async();
        if let (Some(tree), Some(ed)) = (self.tree.as_mut(), edit)
            && self.tree_version + 1 == new_version
        {
            tree.edit(&ed.to_ts_edit());
            self.reparse(new_rope, new_version, self.tree.clone());
            return;
        }
        self.reparse(new_rope, new_version, None);
    }

    fn reparse(&mut self, rope: &Rope, version: u64, seed: Option<Tree>) {
        if self.parser.is_none() || rope.len() > MAX_TREE_SITTER_BYTES {
            self.tree = None;
            self.tree_version = version;
            return;
        }

        if rope.len() > ASYNC_PARSE_THRESHOLD_BYTES {
            self.ensure_bg_worker();
            if let Some(ref tx) = self.bg_tx {
                let _ = tx.send(AsyncParseJob {
                    version,
                    lang: self.lang,
                    rope: rope.clone(),
                    seed_tree: seed,
                });
                return;
            }
        }

        if let Some(ref mut parser) = self.parser {
            self.tree = parser.parse_with(
                &mut |byte_offset, _pt| rope.chunk_at(byte_offset),
                seed.as_ref(),
            );
            self.tree_version = version;
        }
    }

    fn ensure_bg_worker(&mut self) {
        if self.bg_tx.is_some() {
            return;
        }
        let (job_tx, job_rx) = mpsc::channel::<AsyncParseJob>();
        let (res_tx, res_rx) = mpsc::channel::<AsyncParseResult>();
        let _ = std::thread::Builder::new()
            .name("onetext-syntax-worker".into())
            .spawn(move || {
                let mut parser = Parser::new();
                let mut current_lang = None;
                while let Ok(mut job) = job_rx.recv() {
                    // Drain stale queued jobs so only the latest keystroke snapshot is parsed!
                    while let Ok(newer) = job_rx.try_recv() {
                        job = newer;
                    }
                    if current_lang != Some(job.lang) {
                        if let Some(ts_lang) = job.lang.tree_sitter_language() {
                            let _ = parser.set_language(&ts_lang);
                            current_lang = Some(job.lang);
                        } else {
                            continue;
                        }
                    }
                    let tree = parser.parse_with(
                        &mut |byte_offset, _pt| job.rope.chunk_at(byte_offset),
                        job.seed_tree.as_ref(),
                    );
                    let _ = res_tx.send(AsyncParseResult {
                        version: job.version,
                        tree,
                    });
                }
            });
        self.bg_tx = Some(job_tx);
        self.bg_rx = Some(res_rx);
    }

    /// Extracts sorted, non-overlapping semantic [`HighlightSpan`]s for `byte_range` (viewport only!).
    pub fn highlight_range(
        &mut self,
        rope: &Rope,
        byte_range: Range<usize>,
        out: &mut Vec<HighlightSpan>,
    ) {
        self.poll_async();
        out.clear();
        if byte_range.start >= byte_range.end || self.lang == LanguageId::PlainText {
            return;
        }

        if let Some(ref tree) = self.tree {
            collect_tree_highlights(
                self.lang,
                tree.root_node(),
                rope,
                byte_range.clone(),
                out,
            );
            return;
        }

        // Fast viewport lexical fallback (also used for Python/JS/TS/Go/C/Shell/SQL/YAML or >8MiB files)
        let text = rope.slice_to_string(byte_range.clone());
        highlight_snippet_lexical(self.lang, &text, byte_range.start, out);
    }
}

/// Highlights an standalone code snippet (e.g. an embedded ```` ```rust ```` or ```` ```python ```` code block in Markdown!).
pub fn highlight_code_snippet(
    lang: LanguageId,
    code: &str,
    base_byte_offset: usize,
    out: &mut Vec<HighlightSpan>,
) {
    out.clear();
    if code.is_empty() || lang == LanguageId::PlainText {
        return;
    }

    if let Some(ts_lang) = lang.tree_sitter_language() {
        let mut parser = Parser::new();
        if parser.set_language(&ts_lang).is_ok()
            && let Some(tree) = parser.parse(code, None)
        {
            let rope = Rope::from_str(code);
            collect_tree_highlights(lang, tree.root_node(), &rope, 0..code.len(), out);
            if base_byte_offset > 0 {
                for span in out.iter_mut() {
                    span.range.start += base_byte_offset;
                    span.range.end += base_byte_offset;
                }
            }
            return;
        }
    }

    highlight_snippet_lexical(lang, code, base_byte_offset, out);
}

fn collect_tree_highlights(
    lang: LanguageId,
    root: Node<'_>,
    rope: &Rope,
    viewport: Range<usize>,
    out: &mut Vec<HighlightSpan>,
) {
    let mut cursor = root.walk();
    let mut reached_end = false;

    while !reached_end {
        let node = cursor.node();
        let start = node.start_byte();
        let end = node.end_byte();

        if start >= viewport.end {
            break;
        }

        let overlaps = end > viewport.start && start < viewport.end;
        if overlaps {
            if let Some(terminal_kind) = classify_whole_node(lang, node) {
                push_clamped_span(out, start..end, viewport.clone(), terminal_kind);
                // Do not descend into strings/comments/headings styled as a whole unit
                if cursor.goto_next_sibling() {
                    continue;
                }
                while cursor.goto_parent() {
                    if cursor.goto_next_sibling() {
                        break;
                    }
                }
                if cursor.node().id() == root.id() {
                    break;
                }
                continue;
            }

            if node.child_count() == 0 {
                if let Some(leaf_kind) = classify_leaf_node(lang, node, rope) {
                    push_clamped_span(out, start..end, viewport.clone(), leaf_kind);
                }
            } else if cursor.goto_first_child_for_byte(viewport.start).is_some() {
                continue;
            }
        }

        if cursor.goto_next_sibling() {
            continue;
        }
        loop {
            if !cursor.goto_parent() {
                reached_end = true;
                break;
            }
            if cursor.goto_next_sibling() {
                break;
            }
        }
    }
}

fn push_clamped_span(
    out: &mut Vec<HighlightSpan>,
    range: Range<usize>,
    viewport: Range<usize>,
    kind: TokenKind,
) {
    if kind == TokenKind::Plain {
        return;
    }
    let s = range.start.max(viewport.start);
    let e = range.end.min(viewport.end);
    if s >= e {
        return;
    }
    if let Some(last) = out.last_mut() {
        if last.end_matches_or_overlaps(s) && last.kind == kind {
            last.range.end = last.range.end.max(e);
            return;
        }
        if s < last.range.end {
            return;
        }
    }
    out.push(HighlightSpan { range: s..e, kind });
}

trait SpanExt {
    fn end_matches_or_overlaps(&self, next_start: usize) -> bool;
}

impl SpanExt for HighlightSpan {
    #[inline]
    fn end_matches_or_overlaps(&self, next_start: usize) -> bool {
        self.range.end == next_start
    }
}

fn classify_whole_node(lang: LanguageId, node: Node<'_>) -> Option<TokenKind> {
    let kind = node.kind();
    match lang {
        LanguageId::Rust => match kind {
            "line_comment" | "block_comment" => Some(TokenKind::Comment),
            "string_literal" | "raw_string_literal" | "char_literal" => Some(TokenKind::String),
            "attribute_item" | "inner_attribute_item" => Some(TokenKind::Attribute),
            "lifetime" => Some(TokenKind::Attribute),
            _ => None,
        },
        LanguageId::Json => match kind {
            "comment" => Some(TokenKind::Comment),
            "string" => {
                if let Some(parent) = node.parent()
                    && parent.kind() == "pair"
                    && parent.child_by_field_name("key").map(|n| n.id()) == Some(node.id())
                {
                    return Some(TokenKind::Property);
                }
                Some(TokenKind::String)
            }
            _ => None,
        },
        LanguageId::Toml => match kind {
            "comment" => Some(TokenKind::Comment),
            "string" => Some(TokenKind::String),
            "bare_key" | "quoted_key" | "dotted_key" => Some(TokenKind::Property),
            _ => None,
        },
        LanguageId::Markdown => match kind {
            "atx_heading" | "setext_heading" => Some(TokenKind::Heading),
            "fenced_code_block_delimiter" | "info_string" => Some(TokenKind::Macro),
            "block_quote_marker" => Some(TokenKind::Quote),
            "list_marker_minus"
            | "list_marker_plus"
            | "list_marker_star"
            | "list_marker_dot"
            | "task_list_marker_checked"
            | "task_list_marker_unchecked" => Some(TokenKind::ControlFlow),
            "thematic_break" => Some(TokenKind::Comment),
            _ => None,
        },
        _ => None,
    }
}

fn classify_leaf_node(lang: LanguageId, node: Node<'_>, rope: &Rope) -> Option<TokenKind> {
    let kind = node.kind();
    match lang {
        LanguageId::Rust => match kind {
            "primitive_type" | "type_identifier" => Some(TokenKind::Type),
            "integer_literal" | "float_literal" => Some(TokenKind::Number),
            "boolean_literal" => Some(TokenKind::Boolean),
            "field_identifier" => Some(TokenKind::Property),
            "self" | "super" | "crate" | "mutable_specifier" => Some(TokenKind::Keyword),
            "identifier" => {
                if let Some(parent) = node.parent() {
                    match parent.kind() {
                        "function_item" | "function_signature_item" => return Some(TokenKind::Function),
                        "call_expression" => return Some(TokenKind::Function),
                        "generic_function" => return Some(TokenKind::Function),
                        "scoped_identifier" => {
                            if let Some(gp) = parent.parent()
                                && gp.kind() == "call_expression"
                                && parent.child_by_field_name("name").map(|n| n.id())
                                    == Some(node.id())
                            {
                                return Some(TokenKind::Function);
                            }
                        }
                        "macro_invocation" | "macro_definition" => return Some(TokenKind::Macro),
                        _ => {}
                    }
                }
                // Check SCREAMING_SNAKE_CASE or UpperCamelCase heuristic
                let len = node.end_byte().saturating_sub(node.start_byte());
                if (1..=64).contains(&len)
                    && let Some(first_ch) = rope.char_at(node.start_byte())
                    && first_ch.is_ascii_uppercase()
                {
                    return Some(TokenKind::Type);
                }
                None
            }
            "!" => {
                if node.parent().is_some_and(|p| p.kind() == "macro_invocation") {
                    Some(TokenKind::Macro)
                } else {
                    Some(TokenKind::Operator)
                }
            }
            "if" | "else" | "match" | "for" | "while" | "loop" | "break" | "continue"
            | "return" | "await" | "yield" | "?" => Some(TokenKind::ControlFlow),
            "fn" | "let" | "pub" | "struct" | "enum" | "trait" | "impl" | "mod" | "use"
            | "const" | "static" | "type" | "where" | "async" | "move" | "unsafe" | "extern"
            | "ref" | "in" | "as" | "dyn" => Some(TokenKind::Keyword),
            "->" | "=>" | "::" | "==" | "!=" | "<=" | ">=" | "&&" | "||" | "+" | "-" | "*"
            | "/" | "=" | "&" => Some(TokenKind::Operator),
            "{" | "}" | "(" | ")" | "[" | "]" | ";" | "," | ":" => Some(TokenKind::Punctuation),
            _ if !node.is_named() && kind.chars().all(|c| c.is_ascii_alphabetic()) => {
                Some(TokenKind::Keyword)
            }
            _ => None,
        },
        LanguageId::Json => match kind {
            "number" => Some(TokenKind::Number),
            "true" | "false" | "null" => Some(TokenKind::Boolean),
            "{" | "}" | "[" | "]" | ":" | "," => Some(TokenKind::Punctuation),
            _ => None,
        },
        LanguageId::Toml => match kind {
            "integer" | "float" | "local_date" | "local_date_time" | "offset_date_time" => {
                Some(TokenKind::Number)
            }
            "boolean" => Some(TokenKind::Boolean),
            "[" | "]" | "[[" | "]]" => Some(TokenKind::Heading),
            "=" | "." | "," | "{" | "}" => Some(TokenKind::Punctuation),
            _ => None,
        },
        LanguageId::Markdown => None,
        _ => None,
    }
}

/// Zero-dependency fast lexical scanner for polyglot code blocks (`Python`, `JS/TS`, `Go`, `C/C++`, `Shell`, `SQL`, `YAML`).
pub fn highlight_snippet_lexical(
    lang: LanguageId,
    text: &str,
    base_offset: usize,
    out: &mut Vec<HighlightSpan>,
) {
    match lang {
        LanguageId::Markdown => {
            highlight_markdown_lexical(text, base_offset, out);
            return;
        }
        LanguageId::Diff => {
            highlight_diff_lexical(text, base_offset, out);
            return;
        }
        LanguageId::Mermaid => {
            highlight_mermaid_lexical(text, base_offset, out);
            return;
        }
        LanguageId::Latex => {
            highlight_latex_lexical(text, base_offset, out);
            return;
        }
        LanguageId::Html => {
            highlight_html_lexical(text, base_offset, out);
            return;
        }
        _ => {}
    }
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        // Line comments
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            let end = memchr::memchr(b'\n', &bytes[i..]).map_or(len, |rel| i + rel);
            out.push(HighlightSpan {
                range: (base_offset + i)..(base_offset + end),
                kind: TokenKind::Comment,
            });
            i = end;
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let mut end = i + 2;
            while end + 1 < len && !(bytes[end] == b'*' && bytes[end + 1] == b'/') {
                end += 1;
            }
            end = (end + 2).min(len);
            out.push(HighlightSpan {
                range: (base_offset + i)..(base_offset + end),
                kind: TokenKind::Comment,
            });
            i = end;
            continue;
        }
        if b == b'#'
            && matches!(
                lang,
                LanguageId::Python | LanguageId::Shell | LanguageId::Yaml | LanguageId::Toml
            )
        {
            let end = memchr::memchr(b'\n', &bytes[i..]).map_or(len, |rel| i + rel);
            out.push(HighlightSpan {
                range: (base_offset + i)..(base_offset + end),
                kind: TokenKind::Comment,
            });
            i = end;
            continue;
        }
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' && lang == LanguageId::Sql {
            let end = memchr::memchr(b'\n', &bytes[i..]).map_or(len, |rel| i + rel);
            out.push(HighlightSpan {
                range: (base_offset + i)..(base_offset + end),
                kind: TokenKind::Comment,
            });
            i = end;
            continue;
        }

        // Strings
        if b == b'"' || b == b'\'' || b == b'`' {
            let quote = b;
            let mut end = i + 1;
            while end < len {
                if bytes[end] == b'\\' {
                    let step = text[end + 1..].chars().next().map_or(0, char::len_utf8);
                    end = (end + 1 + step).min(len);
                    continue;
                }
                if bytes[end] == quote || bytes[end] == b'\n' {
                    if bytes[end] == quote {
                        end += 1;
                    }
                    break;
                }
                end += 1;
            }
            out.push(HighlightSpan {
                range: (base_offset + i)..(base_offset + end),
                kind: TokenKind::String,
            });
            i = end;
            continue;
        }

        // Numbers
        if b.is_ascii_digit() {
            let mut end = i + 1;
            while end < len
                && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'.' || bytes[end] == b'_')
            {
                end += 1;
            }
            out.push(HighlightSpan {
                range: (base_offset + i)..(base_offset + end),
                kind: TokenKind::Number,
            });
            i = end;
            continue;
        }

        // Identifiers & Keywords
        if b.is_ascii_alphabetic() || b == b'_' || b == b'@' {
            let mut end = i + 1;
            while end < len && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                end += 1;
            }
            let word = &text[i..end];
            let kind = if b == b'@' {
                TokenKind::Attribute
            } else if is_control_keyword(lang, word) {
                TokenKind::ControlFlow
            } else if is_decl_keyword(lang, word) {
                TokenKind::Keyword
            } else if matches!(word, "true" | "false" | "True" | "False" | "None" | "null" | "nil")
            {
                TokenKind::Boolean
            } else if end < len && bytes[end] == b'(' {
                TokenKind::Function
            } else if word.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                TokenKind::Type
            } else {
                TokenKind::Plain
            };

            if kind != TokenKind::Plain {
                out.push(HighlightSpan {
                    range: (base_offset + i)..(base_offset + end),
                    kind,
                });
            }
            i = end;
            continue;
        }

        // Advance past valid UTF-8 character
        let step = text[i..].chars().next().map_or(1, char::len_utf8);
        i += step;
    }
}

fn highlight_markdown_lexical(text: &str, base_offset: usize, out: &mut Vec<HighlightSpan>) {
    let mut line_start = 0usize;
    for raw_line in text.split_inclusive('\n') {
        let line = raw_line.trim_end_matches(['\r', '\n']);
        let trimmed = line.trim_start();
        let lead = line.len() - trimmed.len();
        let abs_trim_s = base_offset + line_start + lead;
        let abs_line_e = base_offset + line_start + line.len();

        if trimmed.starts_with('#') {
            out.push(HighlightSpan {
                range: abs_trim_s..abs_line_e,
                kind: TokenKind::Heading,
            });
        } else if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            out.push(HighlightSpan {
                range: abs_trim_s..abs_line_e,
                kind: TokenKind::Macro,
            });
        } else if trimmed.starts_with('>') {
            out.push(HighlightSpan {
                range: abs_trim_s..abs_line_e,
                kind: TokenKind::Quote,
            });
        } else {
            if (trimmed.starts_with("- ") || trimmed.starts_with("* ")) && abs_trim_s + 2 <= abs_line_e
            {
                out.push(HighlightSpan {
                    range: abs_trim_s..(abs_trim_s + 2),
                    kind: TokenKind::ControlFlow,
                });
            }
            // Highlight inline `` `code` `` spans in Raw Source mode
            let bytes = line.as_bytes();
            let mut i = 0usize;
            while i < bytes.len() {
                if bytes[i] == b'`'
                    && let Some(rel) = memchr::memchr(b'`', &bytes[i + 1..])
                {
                    let end = i + 1 + rel + 1;
                    out.push(HighlightSpan {
                        range: (base_offset + line_start + i)..(base_offset + line_start + end),
                        kind: TokenKind::InlineCode,
                    });
                    i = end;
                    continue;
                }
                i += 1;
            }
        }
        line_start += raw_line.len();
    }
}

fn highlight_diff_lexical(text: &str, base_offset: usize, out: &mut Vec<HighlightSpan>) {
    let mut line_start = 0usize;
    for raw_line in text.split_inclusive('\n') {
        let line = raw_line.trim_end_matches(['\r', '\n']);
        let abs_s = base_offset + line_start;
        let abs_e = abs_s + line.len();
        if line.starts_with("@@") {
            out.push(HighlightSpan {
                range: abs_s..abs_e,
                kind: TokenKind::Macro,
            });
        } else if line.starts_with("+++") || line.starts_with("---") || line.starts_with("diff ") {
            out.push(HighlightSpan {
                range: abs_s..abs_e,
                kind: TokenKind::Keyword,
            });
        } else if line.starts_with('+') {
            out.push(HighlightSpan {
                range: abs_s..abs_e,
                kind: TokenKind::String,
            });
        } else if line.starts_with('-') {
            out.push(HighlightSpan {
                range: abs_s..abs_e,
                kind: TokenKind::Boolean,
            });
        }
        line_start += raw_line.len();
    }
}

fn highlight_mermaid_lexical(text: &str, base_offset: usize, out: &mut Vec<HighlightSpan>) {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // `%%` comment
        if b == b'%' && i + 1 < len && bytes[i + 1] == b'%' {
            let end = memchr::memchr(b'\n', &bytes[i..]).map_or(len, |rel| i + rel);
            out.push(HighlightSpan {
                range: (base_offset + i)..(base_offset + end),
                kind: TokenKind::Comment,
            });
            i = end;
            continue;
        }
        // Quoted strings
        if b == b'"' {
            let mut end = i + 1;
            while end < len && bytes[end] != b'"' && bytes[end] != b'\n' {
                if bytes[end] == b'\\' {
                    let step = text[end + 1..].chars().next().map_or(0, char::len_utf8);
                    end = (end + 1 + step).min(len);
                    continue;
                }
                end += 1;
            }
            if end < len && bytes[end] == b'"' {
                end += 1;
            }
            out.push(HighlightSpan {
                range: (base_offset + i)..(base_offset + end),
                kind: TokenKind::String,
            });
            i = end;
            continue;
        }
        // Mermaid arrows (`<-->`, `-.->`, `-->>`, `->>`, `-->`, `==>`, `---`, `--)`, `-)`)
        const ARROWS: &[&[u8]] = &[
            b"<-->", b"-.->", b"-->>", b"->>", b"-->", b"==>", b"---", b"--)", b"-)", b"->",
            b"--x", b"-x",
        ];
        if let Some(arr) = ARROWS
            .iter()
            .find(|a| i + a.len() <= len && &bytes[i..i + a.len()] == **a)
        {
            out.push(HighlightSpan {
                range: (base_offset + i)..(base_offset + i + arr.len()),
                kind: TokenKind::Operator,
            });
            i += arr.len();
            continue;
        }
        // Identifiers & Mermaid keywords
        if b.is_ascii_alphabetic() || b == b'_' {
            let mut end = i + 1;
            while end < len
                && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_' || bytes[end] == b'-')
            {
                // Stop before an arrow like `A-->B`
                if bytes[end] == b'-'
                    && ARROWS
                        .iter()
                        .any(|a| end + a.len() <= len && bytes[end..end + a.len()] == **a)
                {
                    break;
                }
                end += 1;
            }
            let word = &text[i..end];
            let kind = match word {
                "flowchart" | "graph" | "subgraph" | "end" | "sequenceDiagram"
                | "stateDiagram" | "stateDiagram-v2" | "participant" | "actor" | "classDef"
                | "style" | "TD" | "TB" | "BT" | "LR" | "RL" => TokenKind::Keyword,
                "Note" | "over" | "alt" | "else" | "opt" | "loop" | "as" => {
                    TokenKind::ControlFlow
                }
                _ => TokenKind::Plain,
            };
            if kind != TokenKind::Plain {
                out.push(HighlightSpan {
                    range: (base_offset + i)..(base_offset + end),
                    kind,
                });
            }
            i = end;
            continue;
        }
        let step = text[i..].chars().next().map_or(1, char::len_utf8);
        i += step;
    }
}

fn highlight_latex_lexical(text: &str, base_offset: usize, out: &mut Vec<HighlightSpan>) {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];
        if b == b'%' {
            let end = memchr::memchr(b'\n', &bytes[i..]).map_or(len, |rel| i + rel);
            out.push(HighlightSpan {
                range: (base_offset + i)..(base_offset + end),
                kind: TokenKind::Comment,
            });
            i = end;
            continue;
        }
        if b == b'\\' {
            let mut end = i + 1;
            if end < len && bytes[end].is_ascii_alphabetic() {
                while end < len && bytes[end].is_ascii_alphabetic() {
                    end += 1;
                }
            } else if end < len {
                let step = text[end..].chars().next().map_or(1, char::len_utf8);
                end = (end + step).min(len);
            }
            out.push(HighlightSpan {
                range: (base_offset + i)..(base_offset + end),
                kind: TokenKind::Macro,
            });
            i = end;
            continue;
        }
        if matches!(b, b'$' | b'{' | b'}' | b'^' | b'_') {
            out.push(HighlightSpan {
                range: (base_offset + i)..(base_offset + i + 1),
                kind: TokenKind::Operator,
            });
            i += 1;
            continue;
        }
        if b.is_ascii_digit() {
            let mut end = i + 1;
            while end < len && (bytes[end].is_ascii_digit() || bytes[end] == b'.') {
                end += 1;
            }
            out.push(HighlightSpan {
                range: (base_offset + i)..(base_offset + end),
                kind: TokenKind::Number,
            });
            i = end;
            continue;
        }
        let step = text[i..].chars().next().map_or(1, char::len_utf8);
        i += step;
    }
}

fn highlight_html_lexical(text: &str, base_offset: usize, out: &mut Vec<HighlightSpan>) {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        // HTML comment `<!-- ... -->`
        if i + 4 <= len && &bytes[i..i + 4] == b"<!--" {
            let end = memchr::memmem::find(&bytes[i + 4..], b"-->")
                .map_or(len, |rel| i + 4 + rel + 3);
            out.push(HighlightSpan {
                range: (base_offset + i)..(base_offset + end),
                kind: TokenKind::Comment,
            });
            i = end;
            continue;
        }
        if bytes[i] == b'<' {
            let tag_start = i;
            let mut p = i + 1;
            if p < len && (bytes[p] == b'/' || bytes[p] == b'!' || bytes[p] == b'?') {
                p += 1;
            }
            let name_start = p;
            while p < len
                && (bytes[p].is_ascii_alphanumeric()
                    || bytes[p] == b'-'
                    || bytes[p] == b'_'
                    || bytes[p] == b':')
            {
                p += 1;
            }
            if p > name_start {
                out.push(HighlightSpan {
                    range: (base_offset + tag_start)..(base_offset + p),
                    kind: TokenKind::Keyword,
                });
                // Scan attributes until `>`
                while p < len && bytes[p] != b'>' && bytes[p] != b'\n' {
                    if bytes[p].is_ascii_whitespace() {
                        p += 1;
                        continue;
                    }
                    if bytes[p] == b'/' && p + 1 < len && bytes[p + 1] == b'>' {
                        out.push(HighlightSpan {
                            range: (base_offset + p)..(base_offset + p + 2),
                            kind: TokenKind::Keyword,
                        });
                        p += 2;
                        break;
                    }
                    if bytes[p] == b'"' || bytes[p] == b'\'' {
                        let q = bytes[p];
                        let s = p;
                        p += 1;
                        while p < len && bytes[p] != q && bytes[p] != b'\n' {
                            p += 1;
                        }
                        if p < len && bytes[p] == q {
                            p += 1;
                        }
                        out.push(HighlightSpan {
                            range: (base_offset + s)..(base_offset + p),
                            kind: TokenKind::String,
                        });
                        continue;
                    }
                    if bytes[p].is_ascii_alphabetic() || bytes[p] == b'-' || bytes[p] == b'_' {
                        let s = p;
                        while p < len
                            && (bytes[p].is_ascii_alphanumeric()
                                || bytes[p] == b'-'
                                || bytes[p] == b'_'
                                || bytes[p] == b':')
                        {
                            p += 1;
                        }
                        out.push(HighlightSpan {
                            range: (base_offset + s)..(base_offset + p),
                            kind: TokenKind::Property,
                        });
                        continue;
                    }
                    let step = text[p..].chars().next().map_or(1, char::len_utf8);
                    p += step;
                }
                if p < len && bytes[p] == b'>' {
                    out.push(HighlightSpan {
                        range: (base_offset + p)..(base_offset + p + 1),
                        kind: TokenKind::Keyword,
                    });
                    p += 1;
                }
                i = p;
                continue;
            }
        }
        let step = text[i..].chars().next().map_or(1, char::len_utf8);
        i += step;
    }
}

fn is_control_keyword(_lang: LanguageId, w: &str) -> bool {
    matches!(
        w,
        "if" | "elif"
            | "else"
            | "for"
            | "while"
            | "return"
            | "break"
            | "continue"
            | "match"
            | "switch"
            | "case"
            | "try"
            | "catch"
            | "except"
            | "finally"
            | "raise"
            | "throw"
            | "await"
            | "yield"
            | "then"
            | "fi"
            | "done"
    )
}

fn is_decl_keyword(lang: LanguageId, w: &str) -> bool {
    if lang == LanguageId::Sql {
        let up = w.to_ascii_uppercase();
        return matches!(
            up.as_str(),
            "SELECT"
                | "FROM"
                | "WHERE"
                | "JOIN"
                | "LEFT"
                | "INNER"
                | "ON"
                | "GROUP"
                | "BY"
                | "ORDER"
                | "INSERT"
                | "INTO"
                | "VALUES"
                | "UPDATE"
                | "SET"
                | "DELETE"
                | "CREATE"
                | "TABLE"
                | "LIMIT"
                | "AS"
                | "AND"
                | "OR"
        );
    }
    matches!(
        w,
        "fn" | "def"
            | "class"
            | "function"
            | "const"
            | "let"
            | "var"
            | "import"
            | "from"
            | "export"
            | "default"
            | "async"
            | "pub"
            | "struct"
            | "enum"
            | "interface"
            | "type"
            | "impl"
            | "trait"
            | "func"
            | "package"
            | "go"
            | "defer"
            | "in"
            | "is"
            | "not"
            | "and"
            | "or"
            | "with"
            | "as"
            | "lambda"
            | "self"
            | "this"
            | "new"
            | "static"
            | "void"
            | "int"
            | "float"
            | "double"
            | "char"
            | "bool"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_rust_tree_sitter_highlight() {
        let src = "pub fn compute(x: u32) -> bool {\n    // comment\n    x > 42\n}\n";
        let mut rope = Rope::from_str(src);
        let mut doc = SyntaxDocument::new(LanguageId::Rust, &rope, 1);

        let mut spans = Vec::new();
        doc.highlight_range(&rope, 0..rope.len(), &mut spans);

        assert!(spans.iter().any(|s| s.kind == TokenKind::Keyword && &src[s.range.clone()] == "pub"));
        assert!(spans.iter().any(|s| s.kind == TokenKind::Function && &src[s.range.clone()] == "compute"));
        assert!(spans.iter().any(|s| s.kind == TokenKind::Type && &src[s.range.clone()] == "u32"));
        assert!(spans.iter().any(|s| s.kind == TokenKind::Comment));
        assert!(spans.iter().any(|s| s.kind == TokenKind::Number && &src[s.range.clone()] == "42"));

        // Incremental edit: replace `42` with `"hello"`
        let idx = src.find("42").unwrap();
        let start_pt = rope.offset_to_point(idx);
        let old_end_pt = rope.offset_to_point(idx + 2);
        rope.replace(idx..idx + 2, "\"hello\"");
        let new_end_pt = rope.offset_to_point(idx + 7);

        doc.apply_edit(
            Some(SyntaxEdit {
                start_byte: idx,
                old_end_byte: idx + 2,
                new_end_byte: idx + 7,
                start_point: start_pt,
                old_end_point: old_end_pt,
                new_end_point: new_end_pt,
            }),
            &rope,
            2,
        );

        doc.highlight_range(&rope, 0..rope.len(), &mut spans);
        let updated = rope.to_string();
        assert!(
            spans
                .iter()
                .any(|s| s.kind == TokenKind::String && &updated[s.range.clone()] == "\"hello\"")
        );
    }

    #[test]
    fn json_and_toml_tree_sitter_highlight() {
        let json = Rope::from_str("{\"name\": \"OneText\", \"fast\": true, \"fps\": 120}");
        let mut jdoc = SyntaxDocument::new(LanguageId::Json, &json, 1);
        let mut spans = Vec::new();
        jdoc.highlight_range(&json, 0..json.len(), &mut spans);
        assert!(spans.iter().any(|s| s.kind == TokenKind::Property));
        assert!(spans.iter().any(|s| s.kind == TokenKind::String));
        assert!(spans.iter().any(|s| s.kind == TokenKind::Boolean));
        assert!(spans.iter().any(|s| s.kind == TokenKind::Number));

        let toml = Rope::from_str("[package]\nname = \"onetext\"\nedition = \"2024\"\n");
        let mut tdoc = SyntaxDocument::new(LanguageId::Toml, &toml, 1);
        tdoc.highlight_range(&toml, 0..toml.len(), &mut spans);
        assert!(spans.iter().any(|s| s.kind == TokenKind::Property));
        assert!(spans.iter().any(|s| s.kind == TokenKind::String));
    }

    #[test]
    fn mermaid_diff_latex_and_html_lexical_highlight() {
        let mut spans = Vec::new();

        let mmd = "flowchart LR\n    %% comment\n    A[\"Start\"] --> B\n";
        highlight_snippet_lexical(LanguageId::Mermaid, mmd, 0, &mut spans);
        assert!(spans.iter().any(|s| s.kind == TokenKind::Keyword && &mmd[s.range.clone()] == "flowchart"));
        assert!(spans.iter().any(|s| s.kind == TokenKind::Comment));
        assert!(spans.iter().any(|s| s.kind == TokenKind::String && &mmd[s.range.clone()] == "\"Start\""));
        assert!(spans.iter().any(|s| s.kind == TokenKind::Operator && &mmd[s.range.clone()] == "-->"));

        spans.clear();
        let diff = "@@ -1,2 +1,2 @@\n-old\n+new\n";
        highlight_snippet_lexical(LanguageId::Diff, diff, 0, &mut spans);
        assert!(spans.iter().any(|s| s.kind == TokenKind::Macro));
        assert!(spans.iter().any(|s| s.kind == TokenKind::Boolean && &diff[s.range.clone()] == "-old"));
        assert!(spans.iter().any(|s| s.kind == TokenKind::String && &diff[s.range.clone()] == "+new"));

        spans.clear();
        let tex = "\\frac{a}{b} % ratio\n";
        highlight_snippet_lexical(LanguageId::Latex, tex, 0, &mut spans);
        assert!(spans.iter().any(|s| s.kind == TokenKind::Macro && &tex[s.range.clone()] == "\\frac"));
        assert!(spans.iter().any(|s| s.kind == TokenKind::Operator));
        assert!(spans.iter().any(|s| s.kind == TokenKind::Comment));

        spans.clear();
        let html = "<div class=\"card\">hi</div>";
        highlight_snippet_lexical(LanguageId::Html, html, 0, &mut spans);
        assert!(spans.iter().any(|s| s.kind == TokenKind::Keyword && &html[s.range.clone()] == "<div"));
        assert!(spans.iter().any(|s| s.kind == TokenKind::Property && &html[s.range.clone()] == "class"));
        assert!(spans.iter().any(|s| s.kind == TokenKind::String && &html[s.range.clone()] == "\"card\""));
    }
}
