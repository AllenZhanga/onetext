use std::ops::{Add, AddAssign};

/// Zero-indexed `(row, column)` coordinate where `column` is measured in UTF-8 bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Point {
    pub row: u32,
    pub column: u32,
}

impl Point {
    pub const ZERO: Self = Self { row: 0, column: 0 };

    #[inline]
    pub const fn new(row: u32, column: u32) -> Self {
        Self { row, column }
    }
}

impl Add for Point {
    type Output = Self;

    #[inline]
    fn add(self, rhs: Self) -> Self::Output {
        if rhs.row == 0 {
            Self {
                row: self.row,
                column: self.column + rhs.column,
            }
        } else {
            Self {
                row: self.row + rhs.row,
                column: rhs.column,
            }
        }
    }
}

impl AddAssign for Point {
    #[inline]
    fn add_assign(&mut self, rhs: Self) {
        *self = *self + rhs;
    }
}

/// Zero-indexed `(row, column)` coordinate where `column` is measured in UTF-16 code units (LSP compatible).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Utf16Point {
    pub row: u32,
    pub column: u32,
}

impl Utf16Point {
    pub const ZERO: Self = Self { row: 0, column: 0 };

    #[inline]
    pub const fn new(row: u32, column: u32) -> Self {
        Self { row, column }
    }
}

impl Add for Utf16Point {
    type Output = Self;

    #[inline]
    fn add(self, rhs: Self) -> Self::Output {
        if rhs.row == 0 {
            Self {
                row: self.row,
                column: self.column + rhs.column,
            }
        } else {
            Self {
                row: self.row + rhs.row,
                column: rhs.column,
            }
        }
    }
}

impl AddAssign for Utf16Point {
    #[inline]
    fn add_assign(&mut self, rhs: Self) {
        *self = *self + rhs;
    }
}

/// Associative monoid summary stored on every `SumTree` node.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextSummary {
    /// Total UTF-8 byte length.
    pub bytes: usize,
    /// Total Unicode scalar values (`char` count).
    pub chars: usize,
    /// Total UTF-16 code units.
    pub utf16_len: usize,
    /// Line delta (`row` = count of `\n`, `column` = UTF-8 bytes after last `\n`).
    pub lines: Point,
    /// UTF-16 line delta (`row` = count of `\n`, `column` = UTF-16 units after last `\n`).
    pub lines_utf16: Utf16Point,
    /// UTF-8 byte length before the first `\n` (or total `bytes` if `lines.row == 0`).
    pub first_line_bytes: u32,
    /// Maximum single-line UTF-8 byte length observed within this subtree.
    pub max_line_bytes: u32,
}

impl TextSummary {
    pub const ZERO: Self = Self {
        bytes: 0,
        chars: 0,
        utf16_len: 0,
        lines: Point::ZERO,
        lines_utf16: Utf16Point::ZERO,
        first_line_bytes: 0,
        max_line_bytes: 0,
    };

    /// Computes a `TextSummary` for `text` using an ASCII SIMD fast-path and branchless UTF-8/16 fallback.
    #[allow(clippy::should_implement_trait)]
    #[inline]
    pub fn from_str(text: &str) -> Self {
        let bytes = text.as_bytes();
        if bytes.is_empty() {
            return Self::ZERO;
        }

        if is_ascii_fast(bytes) {
            let mut rows = 0u32;
            let mut line_start = 0usize;
            let mut first_line_bytes = 0u32;
            let mut max_line_bytes = 0u32;

            for nl_idx in memchr::memchr_iter(b'\n', bytes) {
                let line_len = (nl_idx - line_start) as u32;
                if rows == 0 {
                    first_line_bytes = line_len;
                }
                if line_len > max_line_bytes {
                    max_line_bytes = line_len;
                }
                rows += 1;
                line_start = nl_idx + 1;
            }

            let tail_len = (bytes.len() - line_start) as u32;
            if rows == 0 {
                first_line_bytes = tail_len;
            }
            if tail_len > max_line_bytes {
                max_line_bytes = tail_len;
            }

            let len = bytes.len();
            Self {
                bytes: len,
                chars: len,
                utf16_len: len,
                lines: Point::new(rows, tail_len),
                lines_utf16: Utf16Point::new(rows, tail_len),
                first_line_bytes,
                max_line_bytes,
            }
        } else {
            Self::from_utf8_slow(bytes)
        }
    }

    fn from_utf8_slow(bytes: &[u8]) -> Self {
        let mut rows = 0u32;
        let mut line_start = 0usize;
        let mut first_line_bytes = 0u32;
        let mut max_line_bytes = 0u32;

        for nl_idx in memchr::memchr_iter(b'\n', bytes) {
            let line_len = (nl_idx - line_start) as u32;
            if rows == 0 {
                first_line_bytes = line_len;
            }
            if line_len > max_line_bytes {
                max_line_bytes = line_len;
            }
            rows += 1;
            line_start = nl_idx + 1;
        }

        let tail_slice = &bytes[line_start..];
        let tail_bytes = tail_slice.len() as u32;
        if rows == 0 {
            first_line_bytes = tail_bytes;
        }
        if tail_bytes > max_line_bytes {
            max_line_bytes = tail_bytes;
        }

        let (chars, utf16_len) = count_chars_and_utf16(bytes);
        let (_, tail_utf16) = count_chars_and_utf16(tail_slice);

        Self {
            bytes: bytes.len(),
            chars,
            utf16_len,
            lines: Point::new(rows, tail_bytes),
            lines_utf16: Utf16Point::new(rows, tail_utf16 as u32),
            first_line_bytes,
            max_line_bytes,
        }
    }
}

impl Add for TextSummary {
    type Output = Self;

    #[inline]
    fn add(self, rhs: Self) -> Self::Output {
        if self.bytes == 0 {
            return rhs;
        }
        if rhs.bytes == 0 {
            return self;
        }

        let boundary_line_bytes = self.lines.column + rhs.first_line_bytes;
        let max_line_bytes = self
            .max_line_bytes
            .max(rhs.max_line_bytes)
            .max(boundary_line_bytes);
        let first_line_bytes = if self.lines.row == 0 {
            self.first_line_bytes + rhs.first_line_bytes
        } else {
            self.first_line_bytes
        };

        Self {
            bytes: self.bytes + rhs.bytes,
            chars: self.chars + rhs.chars,
            utf16_len: self.utf16_len + rhs.utf16_len,
            lines: self.lines + rhs.lines,
            lines_utf16: self.lines_utf16 + rhs.lines_utf16,
            first_line_bytes,
            max_line_bytes,
        }
    }
}

impl AddAssign for TextSummary {
    #[inline]
    fn add_assign(&mut self, rhs: Self) {
        *self = *self + rhs;
    }
}

/// Fast SWAR 64-bit word scan checking whether `bytes` contains only 7-bit ASCII.
#[inline]
pub fn is_ascii_fast(bytes: &[u8]) -> bool {
    const HIGH_BITS: u64 = 0x8080_8080_8080_8080;
    let (prefix, shorts, suffix) = unsafe { bytes.align_to::<u64>() };
    if prefix.iter().any(|&b| b >= 0x80) {
        return false;
    }
    for chunk in shorts.chunks(4) {
        let mut mask = 0u64;
        for &w in chunk {
            mask |= w;
        }
        if (mask & HIGH_BITS) != 0 {
            return false;
        }
    }
    !suffix.iter().any(|&b| b >= 0x80)
}

/// Branchless count of Unicode scalar values (`chars`) and UTF-16 code units (`utf16_len`) in valid UTF-8.
#[inline]
pub fn count_chars_and_utf16(bytes: &[u8]) -> (usize, usize) {
    let mut chars = 0usize;
    let mut surrogates = 0usize;
    for &b in bytes {
        chars += ((b & 0xC0) != 0x80) as usize;
        surrogates += (b >= 0xF0) as usize;
    }
    (chars, chars + surrogates)
}

/// Clamps `offset` down to the nearest UTF-8 character boundary in `text`.
#[inline]
pub fn floor_char_boundary_str(text: &str, mut offset: usize) -> usize {
    if offset >= text.len() {
        return text.len();
    }
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

/// Converts a local byte offset inside `text` into `(Point, Utf16Point)` deltas.
#[inline]
pub fn slice_offset_to_points(text: &str, offset: usize) -> (Point, Utf16Point) {
    let clamped = floor_char_boundary_str(text, offset);
    let prefix = &text.as_bytes()[..clamped];
    if prefix.is_empty() {
        return (Point::ZERO, Utf16Point::ZERO);
    }
    let mut rows = 0u32;
    let mut last_nl = None;
    for idx in memchr::memchr_iter(b'\n', prefix) {
        rows += 1;
        last_nl = Some(idx);
    }
    let line_start = last_nl.map_or(0, |i| i + 1);
    let tail = &prefix[line_start..];
    let col_bytes = tail.len() as u32;
    let col_utf16 = if is_ascii_fast(tail) {
        col_bytes
    } else {
        count_chars_and_utf16(tail).1 as u32
    };
    (
        Point::new(rows, col_bytes),
        Utf16Point::new(rows, col_utf16),
    )
}

/// Resolves a local `Point` delta inside `text` to a valid UTF-8 byte offset, clamping to line end.
#[inline]
pub fn slice_point_to_offset(text: &str, target: Point) -> usize {
    let bytes = text.as_bytes();
    let mut line_start = 0usize;
    if target.row > 0 {
        let mut remaining_rows = target.row;
        for nl_idx in memchr::memchr_iter(b'\n', bytes) {
            line_start = nl_idx + 1;
            remaining_rows -= 1;
            if remaining_rows == 0 {
                break;
            }
        }
        if remaining_rows > 0 {
            return bytes.len();
        }
    }

    let rest = &bytes[line_start..];
    let line_end = memchr::memchr(b'\n', rest).unwrap_or(rest.len());
    let desired_col = (target.column as usize).min(line_end);
    floor_char_boundary_str(text, line_start + desired_col)
}

/// Resolves a local `Utf16Point` delta inside `text` to a valid UTF-8 byte offset, clamping to line end.
#[inline]
pub fn slice_utf16_to_offset(text: &str, target: Utf16Point) -> usize {
    let bytes = text.as_bytes();
    let mut line_start = 0usize;
    if target.row > 0 {
        let mut remaining_rows = target.row;
        for nl_idx in memchr::memchr_iter(b'\n', bytes) {
            line_start = nl_idx + 1;
            remaining_rows -= 1;
            if remaining_rows == 0 {
                break;
            }
        }
        if remaining_rows > 0 {
            return bytes.len();
        }
    }

    let rest = &text[line_start..];
    let line_end = memchr::memchr(b'\n', rest.as_bytes()).unwrap_or(rest.len());
    let line_str = &rest[..line_end];

    if target.column == 0 {
        return line_start;
    }
    if is_ascii_fast(line_str.as_bytes()) {
        return line_start + (target.column as usize).min(line_str.len());
    }

    let mut utf16_acc = 0u32;
    for (byte_idx, ch) in line_str.char_indices() {
        if utf16_acc >= target.column {
            return line_start + byte_idx;
        }
        let w = ch.len_utf16() as u32;
        if utf16_acc + w > target.column {
            // Target landed inside a surrogate pair; snap to start of character.
            return line_start + byte_idx;
        }
        utf16_acc += w;
    }
    line_start + line_str.len()
}
