use std::hint::black_box;
use std::io::Write;
use std::path::PathBuf;

use criterion::{Criterion, criterion_group, criterion_main};
use onetext_rope::{Bias, Buffer, Point, Rope};

fn ensure_100mb_fixture() -> PathBuf {
    let path = std::env::temp_dir().join("onetext_bench_100mb.log");
    const TARGET_SIZE: u64 = 100 * 1024 * 1024;
    if let Ok(meta) = std::fs::metadata(&path)
        && meta.len() >= TARGET_SIZE
    {
        return path;
    }

    let mut file = std::fs::File::create(&path).expect("create 100MB bench fixture");
    let line = "2026-12-21T02:00:00.123456Z INFO  [onetext::engine::viewport] frame_time_us=312 glyphs=4820 quads=48 status=OK\n";
    let chunk = line.repeat(1024); // ~113 KiB per write
    let mut written = 0u64;
    while written < TARGET_SIZE {
        file.write_all(chunk.as_bytes()).unwrap();
        written += chunk.len() as u64;
    }
    file.flush().unwrap();
    path
}

fn rope_benchmarks(c: &mut Criterion) {
    let fixture_100mb = ensure_100mb_fixture();

    // 1. O(1) Lock-free Snapshot Clone
    let base_buf = Buffer::from_file(1, &fixture_100mb).expect("load 100MB buffer");
    c.bench_function("snapshot_clone_100mb_o1", |b| {
        b.iter(|| black_box(base_buf.snapshot()))
    });

    // 2. 100MB File Open (mmap SumTree construction)
    let mut open_group = c.benchmark_group("large_file_100mb");
    open_group.sample_size(20);
    open_group.bench_function("open_100mb_mmap", |b| {
        b.iter(|| black_box(Rope::from_file(black_box(&fixture_100mb)).unwrap()))
    });
    open_group.finish();

    // 3. O(log N) Coordinate Conversions on 100MB Rope
    let total_lines = base_buf.line_count();
    let mid_row = total_lines / 2;
    let mid_offset = base_buf.point_to_offset(Point::new(mid_row, 24));

    c.bench_function("coord_offset_to_point_100mb", |b| {
        b.iter(|| black_box(base_buf.offset_to_point(black_box(mid_offset))))
    });

    c.bench_function("coord_point_to_offset_100mb", |b| {
        b.iter(|| black_box(base_buf.point_to_offset(black_box(Point::new(mid_row, 24)))))
    });

    c.bench_function("coord_offset_to_utf16_100mb", |b| {
        b.iter(|| black_box(base_buf.offset_to_utf16(black_box(mid_offset))))
    });

    // 4. O(log N) Keystroke Insert + Delete in Middle of 100MB Rope + Anchor Resolution
    c.bench_function("edit_keystroke_middle_100mb", |b| {
        let snap = base_buf.snapshot();
        b.iter(|| {
            let mut working = snap.rope().clone();
            working.insert(black_box(mid_offset), "x");
            working.delete(mid_offset..mid_offset + 1);
            black_box(working)
        })
    });

    c.bench_function("anchor_resolve_after_edits", |b| {
        let mut edited = Buffer::from_str(1, &"fn example() -> u32 { 42 }\n".repeat(4000));
        let anchor = edited.anchor_at(50_000, Bias::Right);
        for i in 0..64 {
            edited.insert(i * 128, "abc");
        }
        let snap = edited.snapshot();
        b.iter(|| black_box(snap.resolve_anchor(black_box(&anchor))))
    });
}

criterion_group!(benches, rope_benchmarks);
criterion_main!(benches);
