use std::fmt;
use std::fs::File;
use std::io;
use std::ops::Range;
use std::path::Path;
use std::sync::{Arc, OnceLock, mpsc};

use memmap2::Mmap;
use smallvec::SmallVec;

use crate::summary::{
    Point, TextSummary, Utf16Point, floor_char_boundary_str, slice_offset_to_points,
    slice_point_to_offset, slice_utf16_to_offset,
};

pub const INLINE_MIN: usize = 512;
pub const INLINE_MAX: usize = 1024;
pub const MAPPED_LEAF_TARGET: usize = 4096;
pub const MIN_CHILDREN: usize = 4;
pub const MAX_CHILDREN: usize = 8;
/// Files >= 1 MiB use zero-copy `mmap` page-sized leaves (falling back cleanly if non-UTF-8).
const MMAP_THRESHOLD_BYTES: u64 = 1024 * 1024;

/// Verified UTF-8 memory-mapped file backing large `Rope` instances with zero heap copy.
pub struct MappedText {
    mmap: Mmap,
}

impl fmt::Debug for MappedText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MappedText")
            .field("len", &self.mmap.len())
            .finish()
    }
}

impl MappedText {
    /// Memory-maps `file` and validates UTF-8 in parallel across hardware threads.
    /// Returns `Ok(None)` if the file contains invalid UTF-8 bytes so caller can lossy-decode.
    fn try_from_file(file: &File, len: usize) -> io::Result<Option<Arc<Self>>> {
        // SAFETY: We treat the mapped file as immutable read-only snapshot bytes.
        let mmap = unsafe { Mmap::map(file)? };
        if mmap.len() != len {
            return Ok(None);
        }
        if !validate_utf8_parallel(&mmap) {
            return Ok(None);
        }
        Ok(Some(Arc::new(Self { mmap })))
    }

    #[inline]
    fn as_str(&self) -> &str {
        // SAFETY: Validated across the entire mapping in `try_from_file`.
        unsafe { std::str::from_utf8_unchecked(&self.mmap) }
    }
}

#[derive(Clone, Debug)]
enum LeafStorage {
    Inline(Arc<str>),
    Mapped {
        file: Arc<MappedText>,
        start: usize,
        end: usize,
    },
}

impl LeafStorage {
    #[inline]
    fn as_str(&self) -> &str {
        match self {
            Self::Inline(s) => s,
            Self::Mapped { file, start, end } => &file.as_str()[*start..*end],
        }
    }

    #[inline]
    fn is_inline(&self) -> bool {
        matches!(self, Self::Inline(_))
    }

    fn subslice(&self, range: Range<usize>) -> Self {
        match self {
            Self::Inline(s) => Self::Inline(Arc::from(&s[range])),
            Self::Mapped { file, start, .. } => Self::Mapped {
                file: Arc::clone(file),
                start: start + range.start,
                end: start + range.end,
            },
        }
    }
}

#[derive(Debug)]
struct InternalNode {
    height: u8,
    summary: TextSummary,
    children: SmallVec<[Arc<Node>; MAX_CHILDREN]>,
    child_summaries: SmallVec<[TextSummary; MAX_CHILDREN]>,
}

#[derive(Debug)]
enum Node {
    Leaf {
        storage: LeafStorage,
        summary: TextSummary,
    },
    Internal(Box<InternalNode>),
}

impl Node {
    fn empty_leaf() -> Arc<Self> {
        Arc::new(Self::Leaf {
            storage: LeafStorage::Inline(Arc::from("")),
            summary: TextSummary::ZERO,
        })
    }

    fn inline_leaf(text: &str) -> Arc<Self> {
        debug_assert!(text.len() <= INLINE_MAX);
        Arc::new(Self::Leaf {
            storage: LeafStorage::Inline(Arc::from(text)),
            summary: TextSummary::from_str(text),
        })
    }

    fn storage_leaf(storage: LeafStorage) -> Arc<Self> {
        let summary = TextSummary::from_str(storage.as_str());
        Arc::new(Self::Leaf { storage, summary })
    }

    fn internal(children: SmallVec<[Arc<Node>; MAX_CHILDREN]>) -> Arc<Self> {
        debug_assert!((2..=MAX_CHILDREN).contains(&children.len()));
        let child_height = children[0].height();
        let mut total = TextSummary::ZERO;
        let mut child_summaries = SmallVec::with_capacity(children.len());
        for child in &children {
            debug_assert_eq!(child.height(), child_height);
            let s = child.summary();
            total += s;
            child_summaries.push(s);
        }
        Arc::new(Self::Internal(Box::new(InternalNode {
            height: child_height + 1,
            summary: total,
            children,
            child_summaries,
        })))
    }

    #[inline]
    fn height(&self) -> u8 {
        match self {
            Self::Leaf { .. } => 0,
            Self::Internal(inner) => inner.height,
        }
    }

    #[inline]
    fn summary(&self) -> TextSummary {
        match self {
            Self::Leaf { summary, .. } => *summary,
            Self::Internal(inner) => inner.summary,
        }
    }
}

/// Persistent immutable UTF-8 B-Tree `SumTree` Rope.
///
/// Cloning a `Rope` is `O(1)` (~10ns, single `Arc` increment) and completely lock-free.
#[derive(Clone, Debug)]
pub struct Rope {
    root: Arc<Node>,
}

impl Default for Rope {
    fn default() -> Self {
        Self::new()
    }
}

impl Rope {
    /// Creates an empty `Rope`.
    #[inline]
    pub fn new() -> Self {
        Self {
            root: Node::empty_leaf(),
        }
    }

    /// Builds a balanced `Rope` from an in-memory `&str`.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(text: &str) -> Self {
        if text.is_empty() {
            return Self::new();
        }
        let leaves = split_str_into_inline_leaves(text);
        Self {
            root: build_tree_from_nodes(leaves),
        }
    }

    /// Loads a file into a `Rope`.
    /// Files `>= 1 MiB` with valid UTF-8 use parallel zero-copy `mmap` `4 KiB` leaves,
    /// enabling `100 MiB+` files to open in milliseconds with minimal RSS.
    pub fn from_file(path: impl AsRef<Path>) -> io::Result<Self> {
        let file = File::open(path.as_ref())?;
        let meta = file.metadata()?;
        let len = meta.len();
        if len == 0 {
            return Ok(Self::new());
        }

        if len >= MMAP_THRESHOLD_BYTES
            && let Ok( usize_len ) = usize::try_from(len)
            && let Some(mapped) = MappedText::try_from_file(&file, usize_len)?
        {
            return Ok(Self::from_mapped_text(mapped));
        }

        let bytes = std::fs::read(path.as_ref())?;
        match std::str::from_utf8(&bytes) {
            Ok(s) => Ok(Self::from_str(s)),
            Err(_) => Ok(Self::from_str(&String::from_utf8_lossy(&bytes))),
        }
    }

    fn from_mapped_text(mapped: Arc<MappedText>) -> Self {
        let text = mapped.as_str();
        if text.is_empty() {
            return Self::new();
        }

        // Partition into ~4 KiB UTF-8 char-aligned slices first.
        let mut ranges = Vec::with_capacity(text.len() / MAPPED_LEAF_TARGET + 2);
        let mut pos = 0usize;
        while pos < text.len() {
            let remaining = text.len() - pos;
            let step = if remaining <= MAPPED_LEAF_TARGET + INLINE_MIN {
                remaining
            } else {
                choose_split_offset(&text[pos..], MAPPED_LEAF_TARGET)
            };
            ranges.push(pos..pos + step);
            pos += step;
        }

        // Summarize leaves in parallel across threads for large files (> 4 MiB).
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .min(16);

        let leaves: Vec<Arc<Node>> = if text.len() >= 4 * 1024 * 1024 && threads > 1 && ranges.len() >= threads * 4 {
            let chunk_size = ranges.len().div_ceil(threads);
            std::thread::scope(|s| {
                let mut handles = Vec::with_capacity(threads);
                for slice in ranges.chunks(chunk_size) {
                    let mapped_ref = Arc::clone(&mapped);
                    handles.push(s.spawn(move || {
                        let full = mapped_ref.as_str();
                        let mut out = Vec::with_capacity(slice.len());
                        for r in slice {
                            let summary = TextSummary::from_str(&full[r.clone()]);
                            out.push(Arc::new(Node::Leaf {
                                storage: LeafStorage::Mapped {
                                    file: Arc::clone(&mapped_ref),
                                    start: r.start,
                                    end: r.end,
                                },
                                summary,
                            }));
                        }
                        out
                    }));
                }
                let mut all = Vec::with_capacity(ranges.len());
                for h in handles {
                    all.extend(h.join().expect("parallel rope leaf builder panicked"));
                }
                all
            })
        } else {
            ranges
                .into_iter()
                .map(|r| {
                    let summary = TextSummary::from_str(&text[r.clone()]);
                    Arc::new(Node::Leaf {
                        storage: LeafStorage::Mapped {
                            file: Arc::clone(&mapped),
                            start: r.start,
                            end: r.end,
                        },
                        summary,
                    })
                })
                .collect()
        };

        Self {
            root: build_tree_from_nodes(leaves),
        }
    }

    /// Total UTF-8 byte length (`O(1)`).
    #[inline]
    pub fn len(&self) -> usize {
        self.root.summary().bytes
    }

    /// Whether the rope is empty (`O(1)`).
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Aggregate monoid summary of the entire document (`O(1)`).
    #[inline]
    pub fn summary(&self) -> TextSummary {
        self.root.summary()
    }

    /// Total number of lines in the document (`>= 1`, `O(1)`).
    #[inline]
    pub fn line_count(&self) -> u32 {
        self.root.summary().lines.row + 1
    }

    /// Longest single line UTF-8 byte length in the document (`O(1)`).
    #[inline]
    pub fn max_line_bytes(&self) -> u32 {
        self.root.summary().max_line_bytes
    }

    /// B-Tree height (`0` for single leaf, `O(1)`).
    #[inline]
    pub fn tree_height(&self) -> u8 {
        self.root.height()
    }

    /// Clamps `offset` down to a valid UTF-8 character boundary (`O(log N)`).
    pub fn floor_char_boundary(&self, offset: usize) -> usize {
        if offset >= self.len() {
            return self.len();
        }
        if offset == 0 {
            return 0;
        }
        let mut node = &self.root;
        let mut base = 0usize;
        loop {
            match node.as_ref() {
                Node::Leaf { storage, .. } => {
                    return base + floor_char_boundary_str(storage.as_str(), offset - base);
                }
                Node::Internal(inner) => {
                    let rel = offset - base;
                    let mut acc = 0usize;
                    let mut chosen = inner.children.len() - 1;
                    for (i, s) in inner.child_summaries.iter().enumerate() {
                        if rel < acc + s.bytes {
                            chosen = i;
                            break;
                        }
                        acc += s.bytes;
                    }
                    base += acc;
                    node = &inner.children[chosen];
                }
            }
        }
    }

    /// Splits `self` at `offset` (clamped to char boundary) into `(left, right)` in `O(log N)`.
    pub fn split(&self, offset: usize) -> (Self, Self) {
        let clamped = self.floor_char_boundary(offset);
        if clamped == 0 {
            return (Self::new(), self.clone());
        }
        if clamped >= self.len() {
            return (self.clone(), Self::new());
        }
        let (l, r) = split_node(&self.root, clamped);
        (
            Self {
                root: l.unwrap_or_else(Node::empty_leaf),
            },
            Self {
                root: r.unwrap_or_else(Node::empty_leaf),
            },
        )
    }

    /// Concatenates two `Rope`s in `O(log N)`, preserving strict height & branching balance.
    pub fn concat(&self, other: &Self) -> Self {
        if self.is_empty() {
            return other.clone();
        }
        if other.is_empty() {
            return self.clone();
        }
        Self {
            root: concat_nodes(Arc::clone(&self.root), Arc::clone(&other.root)),
        }
    }

    /// Replaces UTF-8 byte `range` with `new_text` in `O(log N + |new_text|)`.
    ///
    /// Full-document clear/replace (`0..len`) uses an `O(1)` root swap and offloads large retired
    /// subtrees (`>= 512 KiB`) to a background reaper thread so UI deletion never stalls on allocator drops.
    pub fn replace(&mut self, range: Range<usize>, new_text: &str) {
        let cur_len = self.len();
        let start = self.floor_char_boundary(range.start.min(cur_len));
        let end = self.floor_char_boundary(range.end.min(cur_len).max(start));

        if start == 0 && end == cur_len {
            let replacement = Self::from_str(new_text);
            let old_root = std::mem::replace(&mut self.root, replacement.root);
            retire_large_node_async(old_root);
            return;
        }

        let (left, tail) = self.split(start);
        let (removed, right) = tail.split(end - start);
        let mid = Self::from_str(new_text);
        let old_root = std::mem::replace(&mut self.root, left.concat(&mid).concat(&right).root);
        retire_large_node_async(removed.root);
        retire_large_node_async(old_root);
    }

    /// Inserts `text` at `offset` in `O(log N + |text|)`.
    #[inline]
    pub fn insert(&mut self, offset: usize, text: &str) {
        if !text.is_empty() {
            self.replace(offset..offset, text);
        }
    }

    /// Deletes UTF-8 byte `range` in `O(log N)`.
    #[inline]
    pub fn delete(&mut self, range: Range<usize>) {
        if range.start < range.end {
            self.replace(range, "");
        }
    }

    /// Converts a byte `offset` to `Point(row, column)` in `O(log N)`.
    pub fn offset_to_point(&self, offset: usize) -> Point {
        self.offset_to_points(offset).0
    }

    /// Converts a byte `offset` to LSP-compatible `Utf16Point(row, utf16_col)` in `O(log N)`.
    pub fn offset_to_utf16(&self, offset: usize) -> Utf16Point {
        self.offset_to_points(offset).1
    }

    /// Simultaneously converts byte `offset` to `(Point, Utf16Point)` in a single `O(log N)` descent.
    pub fn offset_to_points(&self, offset: usize) -> (Point, Utf16Point) {
        if offset == 0 || self.is_empty() {
            return (Point::ZERO, Utf16Point::ZERO);
        }
        if offset >= self.len() {
            let s = self.summary();
            return (s.lines, s.lines_utf16);
        }

        let mut node = &self.root;
        let mut rem = offset;
        let mut pt = Point::ZERO;
        let mut pt16 = Utf16Point::ZERO;

        loop {
            match node.as_ref() {
                Node::Leaf { storage, .. } => {
                    let (lp, lp16) = slice_offset_to_points(storage.as_str(), rem);
                    return (pt + lp, pt16 + lp16);
                }
                Node::Internal(inner) => {
                    let mut chosen = inner.children.len() - 1;
                    for (i, s) in inner.child_summaries.iter().enumerate() {
                        if rem < s.bytes {
                            chosen = i;
                            break;
                        }
                        rem -= s.bytes;
                        pt += s.lines;
                        pt16 += s.lines_utf16;
                    }
                    node = &inner.children[chosen];
                }
            }
        }
    }

    /// Converts `Point(row, column)` to a valid UTF-8 byte offset in `O(log N)`, clamping out-of-bounds values.
    pub fn point_to_offset(&self, target: Point) -> usize {
        if self.is_empty() || target == Point::ZERO {
            return 0;
        }
        let total = self.summary();
        if target >= total.lines {
            return total.bytes;
        }

        let mut node = &self.root;
        let mut acc_bytes = 0usize;
        let mut acc_lines = Point::ZERO;

        loop {
            match node.as_ref() {
                Node::Leaf { storage, .. } => {
                    let local_target = if target.row == acc_lines.row {
                        Point::new(0, target.column.saturating_sub(acc_lines.column))
                    } else {
                        Point::new(target.row - acc_lines.row, target.column)
                    };
                    return acc_bytes + slice_point_to_offset(storage.as_str(), local_target);
                }
                Node::Internal(inner) => {
                    let mut chosen = inner.children.len() - 1;
                    for (i, s) in inner.child_summaries.iter().enumerate() {
                        let next_lines = acc_lines + s.lines;
                        if target < next_lines {
                            chosen = i;
                            break;
                        }
                        if target == next_lines {
                            return acc_bytes + s.bytes;
                        }
                        acc_bytes += s.bytes;
                        acc_lines = next_lines;
                    }
                    node = &inner.children[chosen];
                }
            }
        }
    }

    /// Converts `Utf16Point(row, utf16_col)` to a valid UTF-8 byte offset in `O(log N)`, clamping out-of-bounds values.
    pub fn utf16_to_offset(&self, target: Utf16Point) -> usize {
        if self.is_empty() || target == Utf16Point::ZERO {
            return 0;
        }
        let total = self.summary();
        if target >= total.lines_utf16 {
            return total.bytes;
        }

        let mut node = &self.root;
        let mut acc_bytes = 0usize;
        let mut acc_lines = Utf16Point::ZERO;

        loop {
            match node.as_ref() {
                Node::Leaf { storage, .. } => {
                    let local_target = if target.row == acc_lines.row {
                        Utf16Point::new(0, target.column.saturating_sub(acc_lines.column))
                    } else {
                        Utf16Point::new(target.row - acc_lines.row, target.column)
                    };
                    return acc_bytes + slice_utf16_to_offset(storage.as_str(), local_target);
                }
                Node::Internal(inner) => {
                    let mut chosen = inner.children.len() - 1;
                    for (i, s) in inner.child_summaries.iter().enumerate() {
                        let next_lines = acc_lines + s.lines_utf16;
                        if target < next_lines {
                            chosen = i;
                            break;
                        }
                        if target == next_lines {
                            return acc_bytes + s.bytes;
                        }
                        acc_bytes += s.bytes;
                        acc_lines = next_lines;
                    }
                    node = &inner.children[chosen];
                }
            }
        }
    }

    /// Returns the UTF-8 byte range `start..end` of `row` (0-indexed), excluding any trailing `\n`.
    pub fn line_range(&self, row: u32) -> Range<usize> {
        let max_row = self.summary().lines.row;
        if row > max_row {
            return self.len()..self.len();
        }
        let start = self.point_to_offset(Point::new(row, 0));
        let end = if row == max_row {
            self.len()
        } else {
            self.point_to_offset(Point::new(row + 1, 0))
                .saturating_sub(1)
        };
        start..end
    }

    /// Writes the contents of `row` (excluding `\n`) into `buf` without extra intermediate allocations.
    pub fn write_line(&self, row: u32, buf: &mut String) {
        buf.clear();
        let range = self.line_range(row);
        self.write_slice(range, buf);
    }

    /// Appends the UTF-8 text within `range` into `out`.
    pub fn write_slice(&self, range: Range<usize>, out: &mut String) {
        let start = self.floor_char_boundary(range.start.min(self.len()));
        let end = self.floor_char_boundary(range.end.min(self.len()).max(start));
        if start >= end {
            return;
        }
        out.reserve(end - start);
        visit_range(&self.root, 0, start..end, &mut |chunk| {
            out.push_str(chunk);
        });
    }

    /// Materializes a UTF-8 `String` for `range`.
    pub fn slice_to_string(&self, range: Range<usize>) -> String {
        let mut s = String::new();
        self.write_slice(range, &mut s);
        s
    }

    /// Calls `f` sequentially on every `&str` chunk overlapping `range` with zero heap allocation.
    pub fn for_each_chunk_in_range<F: FnMut(&str)>(&self, range: Range<usize>, mut f: F) {
        let start = self.floor_char_boundary(range.start.min(self.len()));
        let end = self.floor_char_boundary(range.end.min(self.len()).max(start));
        if start < end {
            visit_range(&self.root, 0, start..end, &mut f);
        }
    }

    /// Returns the raw `&str` suffix of the leaf chunk containing `byte_offset` (`O(log N)`, zero allocation).
    /// Ideal for streaming directly into `tree_sitter::Parser::parse_with`.
    pub fn chunk_at(&self, byte_offset: usize) -> &str {
        if byte_offset >= self.len() {
            return "";
        }
        let mut node = &self.root;
        let mut rem = byte_offset;
        loop {
            match node.as_ref() {
                Node::Leaf { storage, summary } => {
                    if rem >= summary.bytes {
                        return "";
                    }
                    let s = storage.as_str();
                    let safe_rem = floor_char_boundary_str(s, rem);
                    return &s[safe_rem..];
                }
                Node::Internal(inner) => {
                    let mut chosen = inner.children.len() - 1;
                    for (i, s) in inner.child_summaries.iter().enumerate() {
                        if rem < s.bytes {
                            chosen = i;
                            break;
                        }
                        rem -= s.bytes;
                    }
                    node = &inner.children[chosen];
                }
            }
        }
    }

    /// Returns the character starting at `offset` (clamped down to char boundary), or `None` at EOF.
    pub fn char_at(&self, offset: usize) -> Option<char> {
        if offset >= self.len() {
            return None;
        }
        let clamped = self.floor_char_boundary(offset);
        // Leaf chunks are strictly split on UTF-8 codepoint boundaries, so `chunk_at(clamped)`
        // always starts with the complete UTF-8 character at `clamped`.
        self.chunk_at(clamped).chars().next()
    }

    /// Finds the previous UTF-8 character boundary strictly before `offset` (returns `0` at BOF).
    pub fn prev_char_boundary(&self, offset: usize) -> usize {
        let clamped = self.floor_char_boundary(offset.min(self.len()));
        if clamped == 0 {
            return 0;
        }
        let probe_start = clamped.saturating_sub(4);
        let mut raw = [0u8; 4];
        let mut len = 0usize;
        visit_bytes_range(&self.root, 0, probe_start..clamped, &mut |bytes| {
            let take = (4 - len).min(bytes.len());
            raw[len..len + take].copy_from_slice(&bytes[..take]);
            len += take;
        });
        let mut i = len;
        while i > 0 {
            i -= 1;
            if (raw[i] & 0xC0) != 0x80 {
                return probe_start + i;
            }
        }
        0
    }

    /// Finds the next UTF-8 character boundary strictly after `offset` (clamped to `self.len()`).
    pub fn next_char_boundary(&self, offset: usize) -> usize {
        let clamped = self.floor_char_boundary(offset.min(self.len()));
        if clamped >= self.len() {
            return self.len();
        }
        match self.char_at(clamped) {
            Some(ch) => (clamped + ch.len_utf8()).min(self.len()),
            None => self.len(),
        }
    }

    /// Returns the identifier / word byte range around `offset` (for double-click & `Ctrl+D`).
    pub fn word_range_at(&self, offset: usize) -> Range<usize> {
        let pt = self.offset_to_point(offset);
        let line_range = self.line_range(pt.row);
        if line_range.is_empty() {
            return line_range;
        }
        let line = self.slice_to_string(line_range.clone());
        let local = (offset.saturating_sub(line_range.start)).min(line.len());
        let probe = if local == line.len() && local > 0 {
            floor_char_boundary_str(&line, local - 1)
        } else {
            floor_char_boundary_str(&line, local)
        };
        let Some(center_ch) = line[probe..].chars().next() else {
            return offset..offset;
        };
        let center_cat = char_word_category(center_ch);
        if center_cat == 0 {
            return (line_range.start + probe)..(line_range.start + probe + center_ch.len_utf8());
        }

        let mut start = probe;
        for (idx, ch) in line[..probe].char_indices().rev() {
            if char_word_category(ch) == center_cat {
                start = idx;
            } else {
                break;
            }
        }

        let mut end = probe + center_ch.len_utf8();
        for (rel, ch) in line[end..].char_indices() {
            if char_word_category(ch) == center_cat {
                end = probe + center_ch.len_utf8() + rel + ch.len_utf8();
            } else {
                break;
            }
        }

        (line_range.start + start)..(line_range.start + end)
    }

    /// Finds the previous word boundary before `offset` (`Ctrl+Left` / `Ctrl+Backspace`).
    pub fn prev_word_boundary(&self, offset: usize) -> usize {
        let mut cur = self.floor_char_boundary(offset.min(self.len()));
        if cur == 0 {
            return 0;
        }
        let window_start = cur.saturating_sub(256);
        let actual_start = self.floor_char_boundary(window_start);
        let window = self.slice_to_string(actual_start..cur);
        let mut chars: Vec<(usize, char)> = window.char_indices().collect();
        while let Some((_, ch)) = chars.last() {
            if ch.is_whitespace() {
                cur = actual_start + chars.pop().unwrap().0;
            } else {
                break;
            }
        }
        let Some(&(last_idx, last_ch)) = chars.last() else {
            return cur;
        };
        let cat = char_word_category(last_ch);
        cur = actual_start + last_idx;
        chars.pop();
        while let Some(&(idx, ch)) = chars.last() {
            if !ch.is_whitespace() && char_word_category(ch) == cat {
                cur = actual_start + idx;
                chars.pop();
            } else {
                break;
            }
        }
        cur
    }

    /// Finds the next word boundary after `offset` (`Ctrl+Right` / `Ctrl+Delete`).
    pub fn next_word_boundary(&self, offset: usize) -> usize {
        let cur = self.floor_char_boundary(offset.min(self.len()));
        if cur >= self.len() {
            return self.len();
        }
        let end = self.floor_char_boundary((cur + 256).min(self.len()));
        let window = self.slice_to_string(cur..end);
        let mut iter = window.char_indices().peekable();
        while let Some(&(_, ch)) = iter.peek() {
            if ch.is_whitespace() {
                iter.next();
            } else {
                break;
            }
        }
        let Some((_, first_ch)) = iter.next() else {
            return end;
        };
        let cat = char_word_category(first_ch);
        while let Some(&(idx, ch)) = iter.peek() {
            if !ch.is_whitespace() && char_word_category(ch) == cat {
                iter.next();
            } else {
                return cur + idx;
            }
        }
        end
    }

    /// SIMD-accelerated substring search (`memchr::memmem`) starting at `from_offset`, optionally wrapping around BOF.
    pub fn find_next(&self, needle: &str, from_offset: usize, wrap: bool) -> Option<Range<usize>> {
        if needle.is_empty() || needle.len() > self.len() {
            return None;
        }
        let start = self.floor_char_boundary(from_offset.min(self.len()));
        if let Some(found) = self.find_in_range_first(needle, start..self.len()) {
            return Some(found);
        }
        if wrap && start > 0 {
            let wrap_end = (start + needle.len().saturating_sub(1)).min(self.len());
            return self.find_in_range_first(needle, 0..wrap_end);
        }
        None
    }

    /// Finds up to `limit` non-overlapping occurrences of `needle` inside `range`.
    pub fn find_all_in_range(
        &self,
        needle: &str,
        range: Range<usize>,
        limit: usize,
    ) -> Vec<Range<usize>> {
        let mut matches = Vec::new();
        let start = self.floor_char_boundary(range.start.min(self.len()));
        let end = self.floor_char_boundary(range.end.min(self.len()).max(start));
        if needle.is_empty() || limit == 0 || start >= end {
            return matches;
        }
        let finder = memchr::memmem::Finder::new(needle.as_bytes());
        let overlap_cap = needle.len() - 1;
        let mut tail = Vec::with_capacity(overlap_cap * 2);
        let mut chunk_abs_offset = start;
        let mut stopped = false;

        self.for_each_chunk_in_range(start..end, |chunk| {
            if stopped {
                return;
            }
            let bytes = chunk.as_bytes();

            // 1. Check matches straddling `tail` (from previous chunks) and `bytes`
            if !tail.is_empty() && overlap_cap > 0 {
                let tail_len = tail.len();
                let tail_abs_start = chunk_abs_offset - tail_len;
                let take = overlap_cap.min(bytes.len());
                let mut bridge = Vec::with_capacity(tail_len + take);
                bridge.extend_from_slice(&tail);
                bridge.extend_from_slice(&bytes[..take]);

                let mut pos = 0usize;
                while let Some(rel) = finder.find(&bridge[pos..]) {
                    let hit = pos + rel;
                    if hit < tail_len && hit + needle.len() > tail_len {
                        let abs = tail_abs_start + hit;
                        if matches.last().is_none_or(|last: &Range<usize>| abs >= last.end) {
                            matches.push(abs..(abs + needle.len()));
                            if matches.len() >= limit {
                                stopped = true;
                                return;
                            }
                        }
                    }
                    pos = hit + 1;
                }
            }

            // 2. Check matches wholly inside `bytes`
            let mut pos = 0usize;
            while let Some(rel) = finder.find(&bytes[pos..]) {
                let abs = chunk_abs_offset + pos + rel;
                if matches.last().is_none_or(|last: &Range<usize>| abs >= last.end) {
                    matches.push(abs..(abs + needle.len()));
                    if matches.len() >= limit {
                        stopped = true;
                        return;
                    }
                }
                pos += rel + needle.len();
            }

            // 3. Roll `tail` forward keeping at most `overlap_cap` trailing bytes
            if overlap_cap > 0 {
                if bytes.len() >= overlap_cap {
                    tail.clear();
                    tail.extend_from_slice(&bytes[bytes.len() - overlap_cap..]);
                } else {
                    tail.extend_from_slice(bytes);
                    if tail.len() > overlap_cap {
                        let excess = tail.len() - overlap_cap;
                        tail.drain(..excess);
                    }
                }
            }
            chunk_abs_offset += bytes.len();
        });

        matches
    }

    fn find_in_range_first(&self, needle: &str, range: Range<usize>) -> Option<Range<usize>> {
        self.find_all_in_range(needle, range, 1).into_iter().next()
    }

    /// Debug/test helper verifying all B-Tree height, branching, and summary invariants recursively.
    pub fn assert_invariants(&self) {
        check_node_invariants(&self.root, true);
    }
}

impl fmt::Display for Rope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut err = Ok(());
        self.for_each_chunk_in_range(0..self.len(), |chunk| {
            if err.is_ok() {
                err = f.write_str(chunk);
            }
        });
        err
    }
}

impl From<&str> for Rope {
    fn from(value: &str) -> Self {
        Self::from_str(value)
    }
}

impl From<String> for Rope {
    fn from(value: String) -> Self {
        Self::from_str(&value)
    }
}

fn visit_range<F: FnMut(&str)>(node: &Arc<Node>, base: usize, range: Range<usize>, f: &mut F) {
    match node.as_ref() {
        Node::Leaf { storage, summary } => {
            let node_end = base + summary.bytes;
            let txt = storage.as_str();
            let s = floor_char_boundary_str(txt, range.start.max(base) - base);
            let e = floor_char_boundary_str(txt, range.end.min(node_end) - base);
            if s < e {
                f(&txt[s..e]);
            }
        }
        Node::Internal(inner) => {
            let mut acc = base;
            for (child, s) in inner.children.iter().zip(inner.child_summaries.iter()) {
                let child_end = acc + s.bytes;
                if child_end > range.start && acc < range.end {
                    visit_range(child, acc, range.clone(), f);
                }
                acc = child_end;
                if acc >= range.end {
                    break;
                }
            }
        }
    }
}

fn visit_bytes_range<F: FnMut(&[u8])>(
    node: &Arc<Node>,
    base: usize,
    range: Range<usize>,
    f: &mut F,
) {
    match node.as_ref() {
        Node::Leaf { storage, summary } => {
            let node_end = base + summary.bytes;
            let s = range.start.max(base) - base;
            let e = range.end.min(node_end) - base;
            if s < e {
                f(&storage.as_str().as_bytes()[s..e]);
            }
        }
        Node::Internal(inner) => {
            let mut acc = base;
            for (child, s) in inner.children.iter().zip(inner.child_summaries.iter()) {
                let child_end = acc + s.bytes;
                if child_end > range.start && acc < range.end {
                    visit_bytes_range(child, acc, range.clone(), f);
                }
                acc = child_end;
                if acc >= range.end {
                    break;
                }
            }
        }
    }
}

/// Chooses a valid UTF-8 split offset near `target`, preferring right after `\n` for line locality.
fn choose_split_offset(text: &str, target: usize) -> usize {
    if text.len() <= target {
        return text.len();
    }
    let window_min = target.saturating_sub(target / 4).max(1);
    let hi = floor_char_boundary_str(text, target);
    let lo = floor_char_boundary_str(text, window_min).max(1);
    if lo < hi
        && let Some(rel_nl) = memchr::memrchr(b'\n', &text.as_bytes()[lo..hi])
    {
        return lo + rel_nl + 1;
    }
    if hi > 0 {
        hi
    } else {
        text.chars().next().map_or(text.len(), char::len_utf8)
    }
}

fn split_str_into_inline_leaves(text: &str) -> Vec<Arc<Node>> {
    let mut leaves = Vec::with_capacity(text.len() / INLINE_MAX + 1);
    let mut pos = 0usize;
    while pos < text.len() {
        let rem = text.len() - pos;
        let step = if rem <= INLINE_MAX {
            rem
        } else if rem < INLINE_MAX + INLINE_MIN {
            choose_split_offset(&text[pos..], rem / 2)
        } else {
            choose_split_offset(&text[pos..], INLINE_MAX)
        };
        leaves.push(Node::inline_leaf(&text[pos..pos + step]));
        pos += step;
    }
    leaves
}

fn build_tree_from_nodes(mut level: Vec<Arc<Node>>) -> Arc<Node> {
    if level.is_empty() {
        return Node::empty_leaf();
    }
    while level.len() > 1 {
        let n = level.len();
        let mut next = Vec::with_capacity(n.div_ceil(MAX_CHILDREN));
        let mut idx = 0usize;
        while idx < n {
            let rem = n - idx;
            let take = if rem <= MAX_CHILDREN {
                rem
            } else if rem < MAX_CHILDREN + MIN_CHILDREN {
                rem / 2
            } else {
                MAX_CHILDREN
            };
            let group: SmallVec<[Arc<Node>; MAX_CHILDREN]> =
                level[idx..idx + take].iter().cloned().collect();
            next.push(Node::internal(group));
            idx += take;
        }
        level = next;
    }
    level.pop().unwrap()
}

fn tree_from_valid_siblings(siblings: &[Arc<Node>]) -> Option<Arc<Node>> {
    match siblings.len() {
        0 => None,
        1 => Some(Arc::clone(&siblings[0])),
        _ => {
            debug_assert!(siblings.len() <= MAX_CHILDREN);
            let group: SmallVec<[Arc<Node>; MAX_CHILDREN]> = siblings.iter().cloned().collect();
            Some(Node::internal(group))
        }
    }
}

fn split_node(node: &Arc<Node>, offset: usize) -> (Option<Arc<Node>>, Option<Arc<Node>>) {
    let total = node.summary().bytes;
    if offset == 0 {
        return (None, Some(Arc::clone(node)));
    }
    if offset >= total {
        return (Some(Arc::clone(node)), None);
    }

    match node.as_ref() {
        Node::Leaf { storage, .. } => {
            let s = storage.as_str();
            let mid = floor_char_boundary_str(s, offset);
            if mid == 0 {
                return (None, Some(Arc::clone(node)));
            }
            if mid >= s.len() {
                return (Some(Arc::clone(node)), None);
            }
            let left = Node::storage_leaf(storage.subslice(0..mid));
            let right = Node::storage_leaf(storage.subslice(mid..s.len()));
            (Some(left), Some(right))
        }
        Node::Internal(inner) => {
            let mut acc = 0usize;
            let mut idx = inner.children.len() - 1;
            for (i, s) in inner.child_summaries.iter().enumerate() {
                if offset <= acc + s.bytes {
                    idx = i;
                    break;
                }
                acc += s.bytes;
            }

            let (mid_left, mid_right) = split_node(&inner.children[idx], offset - acc);
            let left_prefix = tree_from_valid_siblings(&inner.children[..idx]);
            let right_suffix = tree_from_valid_siblings(&inner.children[idx + 1..]);

            let left_tree = match (left_prefix, mid_left) {
                (Some(a), Some(b)) => Some(concat_nodes(a, b)),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };

            let right_tree = match (mid_right, right_suffix) {
                (Some(a), Some(b)) => Some(concat_nodes(a, b)),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };

            (left_tree, right_tree)
        }
    }
}

fn concat_nodes(left: Arc<Node>, right: Arc<Node>) -> Arc<Node> {
    if left.summary().bytes == 0 {
        return right;
    }
    if right.summary().bytes == 0 {
        return left;
    }

    let hl = left.height();
    let hr = right.height();

    if hl == 0 && hr == 0 {
        return concat_leaves(left, right);
    }

    if hl == hr {
        let l_children = match left.as_ref() {
            Node::Internal(inner) => &inner.children,
            Node::Leaf { .. } => unreachable!(),
        };
        let r_children = match right.as_ref() {
            Node::Internal(inner) => &inner.children,
            Node::Leaf { .. } => unreachable!(),
        };
        let mut combined: Vec<Arc<Node>> =
            Vec::with_capacity(l_children.len() + r_children.len());
        combined.extend(l_children.iter().cloned());
        combined.extend(r_children.iter().cloned());
        return pack_children_at_height(combined);
    }

    if hl > hr {
        let l_children = match left.as_ref() {
            Node::Internal(inner) => &inner.children,
            Node::Leaf { .. } => unreachable!(),
        };
        let last_idx = l_children.len() - 1;
        let merged_tail = concat_nodes(Arc::clone(&l_children[last_idx]), right);
        let mut combined: Vec<Arc<Node>> = Vec::with_capacity(l_children.len() + 1);
        combined.extend(l_children[..last_idx].iter().cloned());
        if merged_tail.height() == hl - 1 {
            combined.push(merged_tail);
        } else {
            debug_assert_eq!(merged_tail.height(), hl);
            if let Node::Internal(inner) = merged_tail.as_ref() {
                combined.extend(inner.children.iter().cloned());
            }
        }
        return pack_children_at_height(combined);
    }

    // hl < hr
    let r_children = match right.as_ref() {
        Node::Internal(inner) => &inner.children,
        Node::Leaf { .. } => unreachable!(),
    };
    let merged_head = concat_nodes(left, Arc::clone(&r_children[0]));
    let mut combined: Vec<Arc<Node>> = Vec::with_capacity(r_children.len() + 1);
    if merged_head.height() == hr - 1 {
        combined.push(merged_head);
    } else {
        debug_assert_eq!(merged_head.height(), hr);
        if let Node::Internal(inner) = merged_head.as_ref() {
            combined.extend(inner.children.iter().cloned());
        }
    }
    combined.extend(r_children[1..].iter().cloned());
    pack_children_at_height(combined)
}

fn concat_leaves(left: Arc<Node>, right: Arc<Node>) -> Arc<Node> {
    let (ls, l_sum) = match left.as_ref() {
        Node::Leaf { storage, summary } => (storage, *summary),
        Node::Internal(_) => unreachable!(),
    };
    let (rs, r_sum) = match right.as_ref() {
        Node::Leaf { storage, summary } => (storage, *summary),
        Node::Internal(_) => unreachable!(),
    };

    let total = l_sum.bytes + r_sum.bytes;
    let should_coalesce = total <= INLINE_MAX
        && ((ls.is_inline() && rs.is_inline())
            || l_sum.bytes < INLINE_MIN / 2
            || r_sum.bytes < INLINE_MIN / 2);

    if should_coalesce {
        let mut merged = String::with_capacity(total);
        merged.push_str(ls.as_str());
        merged.push_str(rs.as_str());
        return Node::inline_leaf(&merged);
    }

    if ls.is_inline()
        && rs.is_inline()
        && (l_sum.bytes < INLINE_MIN || r_sum.bytes < INLINE_MIN)
        && total <= INLINE_MAX * 2
    {
        let mut merged = String::with_capacity(total);
        merged.push_str(ls.as_str());
        merged.push_str(rs.as_str());
        let split_at = choose_split_offset(&merged, total / 2);
        let a = Node::inline_leaf(&merged[..split_at]);
        let b = Node::inline_leaf(&merged[split_at..]);
        let mut group = SmallVec::new();
        group.push(a);
        group.push(b);
        return Node::internal(group);
    }

    let mut group = SmallVec::new();
    group.push(left);
    group.push(right);
    Node::internal(group)
}

fn pack_children_at_height(children: Vec<Arc<Node>>) -> Arc<Node> {
    let k = children.len();
    debug_assert!((2..=MAX_CHILDREN * 2).contains(&k));
    if k <= MAX_CHILDREN {
        let group: SmallVec<[Arc<Node>; MAX_CHILDREN]> = children.into_iter().collect();
        Node::internal(group)
    } else {
        let mid = k / 2;
        debug_assert!(mid >= MIN_CHILDREN && (k - mid) >= MIN_CHILDREN);
        let left_group: SmallVec<[Arc<Node>; MAX_CHILDREN]> =
            children[..mid].iter().cloned().collect();
        let right_group: SmallVec<[Arc<Node>; MAX_CHILDREN]> =
            children[mid..].iter().cloned().collect();
        let mut root_group = SmallVec::new();
        root_group.push(Node::internal(left_group));
        root_group.push(Node::internal(right_group));
        Node::internal(root_group)
    }
}

fn validate_utf8_parallel(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return true;
    }
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(16);
    if bytes.len() < 4 * 1024 * 1024 || threads <= 1 {
        return std::str::from_utf8(bytes).is_ok();
    }

    // Split on non-continuation bytes `(b & 0xC0) != 0x80` so valid multi-byte codepoints
    // across chunk boundaries aren't artificially torn.
    let approx = bytes.len().div_ceil(threads);
    let mut cuts = Vec::with_capacity(threads + 1);
    cuts.push(0usize);
    let mut next = approx;
    while next < bytes.len() {
        let mut p = next;
        while p < bytes.len() && (bytes[p] & 0xC0) == 0x80 {
            p += 1;
        }
        if p > *cuts.last().unwrap() && p < bytes.len() {
            cuts.push(p);
        }
        next = p.saturating_add(approx);
    }
    cuts.push(bytes.len());

    std::thread::scope(|s| {
        let mut handles = Vec::with_capacity(cuts.len() - 1);
        for w in cuts.windows(2) {
            let slice = &bytes[w[0]..w[1]];
            handles.push(s.spawn(move || std::str::from_utf8(slice).is_ok()));
        }
        handles
            .into_iter()
            .all(|h| h.join().unwrap_or(false))
    })
}

fn check_node_invariants(node: &Arc<Node>, is_root: bool) {
    match node.as_ref() {
        Node::Leaf { storage, summary } => {
            let s = storage.as_str();
            if !is_root {
                assert!(!s.is_empty(), "non-root leaf must not be empty");
            }
            assert_eq!(*summary, TextSummary::from_str(s));
        }
        Node::Internal(inner) => {
            assert_eq!(inner.children.len(), inner.child_summaries.len());
            if is_root {
                assert!(
                    (2..=MAX_CHILDREN).contains(&inner.children.len()),
                    "root children out of bounds: {}",
                    inner.children.len()
                );
            } else {
                assert!(
                    (MIN_CHILDREN..=MAX_CHILDREN).contains(&inner.children.len()),
                    "internal node children out of bounds: {}",
                    inner.children.len()
                );
            }
            let mut acc = TextSummary::ZERO;
            for (c, cs) in inner.children.iter().zip(inner.child_summaries.iter()) {
                assert_eq!(c.height() + 1, inner.height, "B-Tree height mismatch");
                assert_eq!(c.summary(), *cs, "cached child summary mismatch");
                check_node_invariants(c, false);
                acc += *cs;
            }
            assert_eq!(
                inner.summary, acc,
                "internal node aggregate summary mismatch"
            );
        }
    }
}

/// Offloads dropping large retired `Arc<Node>` subtrees (`>= 512 KiB`) onto a background reaper thread
/// so `Ctrl+A -> Delete` or huge replacements return in nanoseconds on the UI thread.
fn retire_large_node_async(node: Arc<Node>) {
    const ASYNC_DROP_THRESHOLD: usize = 512 * 1024;
    if node.summary().bytes < ASYNC_DROP_THRESHOLD || Arc::strong_count(&node) > 1 {
        return;
    }
    static REAPER: OnceLock<mpsc::Sender<Arc<Node>>> = OnceLock::new();
    let tx = REAPER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Arc<Node>>();
        let _ = std::thread::Builder::new()
            .name("onetext-rope-reaper".into())
            .spawn(move || {
                while let Ok(retired) = rx.recv() {
                    drop(retired);
                }
            });
        tx
    });
    let _ = tx.send(node);
}

#[inline]
fn char_word_category(ch: char) -> u8 {
    if ch.is_whitespace() {
        0
    } else if ch.is_alphanumeric() || ch == '_' {
        1
    } else {
        2
    }
}
