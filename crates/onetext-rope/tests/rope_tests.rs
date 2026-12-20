use std::io::Write;

use onetext_rope::{Anchor, Bias, Buffer, Point, Rope, TextSummary, Utf16Point};

struct XorShift64(u64);

impl XorShift64 {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn gen_range(&mut self, upper: usize) -> usize {
        if upper == 0 {
            0
        } else {
            (self.next() as usize) % upper
        }
    }
}

#[test]
fn monoid_summary_associativity_and_utf16() {
    let samples = [
        "",
        "hello",
        "world\n",
        "第一行中文\n第二行 mixed 🦀 emoji!",
        "\n\n\n",
        "🚀✨🔥 multi-surrogate line without newline",
        "trailing\nshort",
    ];

    for a in &samples {
        for b in &samples {
            for c in &samples {
                let sa = TextSummary::from_str(a);
                let sb = TextSummary::from_str(b);
                let sc = TextSummary::from_str(c);
                assert_eq!(
                    (sa + sb) + sc,
                    sa + (sb + sc),
                    "non-associative summary for ({a:?}, {b:?}, {c:?})"
                );

                let combined = format!("{a}{b}{c}");
                let direct = TextSummary::from_str(&combined);
                assert_eq!(sa + sb + sc, direct);
                assert_eq!(direct.utf16_len, combined.encode_utf16().count());
                assert_eq!(direct.chars, combined.chars().count());
            }
        }
    }
}

#[test]
fn coordinate_conversions_ascii_cjk_emoji_multileaf() {
    let mut doc = String::new();
    for i in 0..400 {
        doc.push_str(&format!(
            "Line {i:04}: fn 计算_{i}(x: i32) -> &'static str {{ \"🦀 OneText 极速内核 🚀\" }}\n"
        ));
    }

    let rope = Rope::from_str(&doc);
    rope.assert_invariants();
    assert!(rope.tree_height() >= 2);
    assert_eq!(rope.to_string(), doc);
    assert_eq!(rope.line_count(), 401);

    let mut expected_row = 0u32;
    let mut line_byte_col = 0u32;
    let mut line_utf16_col = 0u32;

    for (byte_offset, ch) in doc.char_indices() {
        let (pt, pt16) = rope.offset_to_points(byte_offset);
        assert_eq!(pt, Point::new(expected_row, line_byte_col));
        assert_eq!(pt16, Utf16Point::new(expected_row, line_utf16_col));
        assert_eq!(rope.point_to_offset(pt), byte_offset);
        assert_eq!(rope.utf16_to_offset(pt16), byte_offset);

        if ch == '\n' {
            // Clamping past end of line must return exact byte_offset of '\n'
            assert_eq!(
                rope.point_to_offset(Point::new(expected_row, u32::MAX)),
                byte_offset
            );
            assert_eq!(
                rope.utf16_to_offset(Utf16Point::new(expected_row, u32::MAX)),
                byte_offset
            );
            expected_row += 1;
            line_byte_col = 0;
            line_utf16_col = 0;
        } else {
            line_byte_col += ch.len_utf8() as u32;
            line_utf16_col += ch.len_utf16() as u32;
        }
    }
}

#[test]
fn randomized_fuzz_edits_preserve_btree_invariants_and_snapshots() {
    let alphabet = [
        "a",
        "xyz",
        "\n",
        "fn main() {\n    println!(\"hello\");\n}\n",
        "中文段落与飞书块级排版测试 ",
        "🦀🚀",
        "    ",
        "| Col A | Col B |\n| --- | --- |\n",
    ];

    let mut rng = XorShift64(0x9E37_79B9_7F4A_7C15);
    let mut reference = String::new();
    let mut buffer = Buffer::new(1);
    let mut saved_snapshots = Vec::new();

    for step in 0..1500 {
        let char_boundaries: Vec<usize> = reference
            .char_indices()
            .map(|(i, _)| i)
            .chain(std::iter::once(reference.len()))
            .collect();

        let i1 = char_boundaries[rng.gen_range(char_boundaries.len())];
        let i2 = char_boundaries[rng.gen_range(char_boundaries.len())];
        let (start, end) = if i1 <= i2 { (i1, i2) } else { (i2, i1) };
        // Keep edits small-to-medium so the document grows across multiple B-Tree heights.
        let end = if end - start > 128 && rng.gen_range(4) != 0 {
            let mut clamped_end = start + 32;
            while clamped_end < reference.len() && !reference.is_char_boundary(clamped_end) {
                clamped_end += 1;
            }
            clamped_end.min(end)
        } else {
            end
        };

        let insert_piece = if rng.gen_range(5) == 0 {
            ""
        } else {
            alphabet[rng.gen_range(alphabet.len())]
        };

        reference.replace_range(start..end, insert_piece);
        buffer.edit(start..end, insert_piece);

        if step % 25 == 0 {
            buffer.rope().assert_invariants();
            assert_eq!(buffer.rope().to_string(), reference);
            saved_snapshots.push((buffer.snapshot(), reference.clone()));
        }
    }

    buffer.rope().assert_invariants();
    assert_eq!(buffer.rope().to_string(), reference);

    // Verify all historical O(1) snapshots remained 100% immutable!
    for (snap, expected) in saved_snapshots {
        assert_eq!(snap.to_string(), expected);
    }
}

#[test]
fn logical_anchors_and_persistent_radix_log_over_5000_edits() {
    let mut buf = Buffer::from_str(42, "HEADER\nBODY_TARGET\nFOOTER");
    let snap0 = buf.snapshot();

    // Create anchors around "BODY_TARGET" (bytes 7..18)
    let body_start = snap0.anchor_at(7, Bias::Right);
    let body_end = snap0.anchor_at(18, Bias::Left);
    let cursor_left = snap0.anchor_at(7, Bias::Left);

    // Perform 5,000 prefix & suffix edits to exercise base-32 radix tree growth (> 1,024 & > 4,096)
    for i in 0..2500 {
        buf.insert(0, "p");
        let eof = buf.len();
        buf.insert(eof, if i % 10 == 0 { "\ns" } else { "s" });
    }
    assert_eq!(buf.version(), 5000);

    let snap_mid = buf.snapshot();
    let resolved_start = snap_mid.resolve_anchor(&body_start);
    let resolved_end = snap_mid.resolve_anchor(&body_end);
    assert_eq!(
        snap_mid.slice_to_string(resolved_start..resolved_end),
        "BODY_TARGET"
    );

    // Insert right at `resolved_start`: `cursor_left` (Bias::Left) stays before, `body_start` (Bias::Right) moves after!
    let fresh_left = snap_mid.anchor_at(resolved_start, Bias::Left);
    let fresh_right = snap_mid.anchor_at(resolved_start, Bias::Right);
    buf.insert(resolved_start, ">>");

    let snap_after = buf.snapshot();
    assert_eq!(snap_after.resolve_anchor(&fresh_left), resolved_start);
    assert_eq!(snap_after.resolve_anchor(&fresh_right), resolved_start + 2);
    assert_eq!(snap_after.resolve_anchor(&cursor_left), resolved_start);
    assert_eq!(snap_after.resolve_anchor(&Anchor::MIN), 0);
    assert_eq!(snap_after.resolve_anchor(&Anchor::MAX), snap_after.len());
}

#[test]
fn mmap_large_file_load_and_cow_edits() {
    let tmp_path = std::env::temp_dir().join(format!(
        "onetext_rope_mmap_test_{}.txt",
        std::process::id()
    ));

    {
        let mut f = std::fs::File::create(&tmp_path).expect("create temp mmap file");
        let line = "2026-12-21T01:55:00Z INFO [onetext::core] mmap zero-copy leaf chunk line 🦀\n";
        // Write ~2.5 MiB (>= 1 MiB MMAP_THRESHOLD_BYTES)
        let block = line.repeat(512);
        for _ in 0..64 {
            f.write_all(block.as_bytes()).unwrap();
        }
        f.flush().unwrap();
    }

    let mut buf = Buffer::from_file(1, &tmp_path).expect("mmap load");
    buf.rope().assert_invariants();
    let expected_lines = 512 * 64 + 1;
    assert_eq!(buf.line_count(), expected_lines);

    // Edit in the middle of the mmap-backed Rope (Copy-on-Write split)
    let mid_offset = buf.point_to_offset(Point::new(10_000, 10));
    let anchor = buf.anchor_after(mid_offset);
    buf.insert(mid_offset, "/* COW_INSERT */");
    buf.rope().assert_invariants();
    assert_eq!(buf.resolve_anchor(&anchor), mid_offset + 16);

    let mut line_buf = String::new();
    buf.write_line(10_000, &mut line_buf);
    assert!(line_buf.contains("/* COW_INSERT */"));

    let _ = std::fs::remove_file(&tmp_path);
}

#[test]
fn exhaustive_utf8_char_at_word_and_search_every_byte_offset() {
    // Reproduces the exact mixed ASCII + 3-byte CJK + 4-byte Emoji byte alignment (`bytes 3..6`)
    // that triggered the `char_at` boundary bug in PID 75411, across multi-leaf boundaries!
    let sample = concat!(
        "# 一级标题 OneText (M1 + M2) — 极速代码与飞书级 Markdown 统一工作台 🦀🚀\n",
        "| 模块 | 核心能力 | 实测帧耗时 |\n",
        "- [x] 系统剪贴板 `Ctrl+C / Ctrl+X / Ctrl+V` 与 `O(1)` 撤销\n",
    );
    let full = sample.repeat(32); // > 8 KiB across many B-Tree leaves
    let rope = Rope::from_str(&full);
    rope.assert_invariants();

    // Probe EVERY single raw byte index `0..=rope.len()`, including mid-character continuation bytes!
    for raw_idx in 0..=rope.len() {
        let clamped = rope.floor_char_boundary(raw_idx);
        assert!(full.is_char_boundary(clamped));
        assert_eq!(rope.char_at(raw_idx), full[clamped..].chars().next());

        let next = rope.next_char_boundary(raw_idx);
        let prev = rope.prev_char_boundary(raw_idx);
        assert!(full.is_char_boundary(next));
        assert!(full.is_char_boundary(prev));

        if raw_idx % 7 == 0 {
            let wr = rope.word_range_at(raw_idx);
            assert!(full.is_char_boundary(wr.start) && full.is_char_boundary(wr.end));
            assert!(full.is_char_boundary(rope.prev_word_boundary(raw_idx)));
            assert!(full.is_char_boundary(rope.next_word_boundary(raw_idx)));
        }
    }

    // Verify cross-chunk SIMD substring search with short and long UTF-8 needles
    let hits = rope.find_all_in_range("飞书级 Markdown", 0..rope.len(), 100);
    assert_eq!(hits.len(), 32);
    for h in hits {
        assert_eq!(&full[h], "飞书级 Markdown");
    }
}
