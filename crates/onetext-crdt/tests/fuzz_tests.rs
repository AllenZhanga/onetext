use onetext_crdt::{
    AnchorBias, CollabUndoManager, CrdtDoc, CrdtOp, SEED_REPLICA, TextPatch, UndoKind,
};

/// Simple deterministic PRNG (xorshift64*) for reproducible 100k fuzzing.
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn range(&mut self, upper: usize) -> usize {
        if upper == 0 {
            0
        } else {
            (self.next_u64() as usize) % upper
        }
    }

    fn bool_pct(&mut self, pct: usize) -> bool {
        self.range(100) < pct
    }
}

fn floor_cb(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn apply_patches_to_string(s: &mut String, patches: &[TextPatch]) {
    for p in patches {
        assert!(
            p.byte_range.start <= p.byte_range.end && p.byte_range.end <= s.len(),
            "patch range {:?} out of bounds for len {}",
            p.byte_range,
            s.len()
        );
        assert!(
            s.is_char_boundary(p.byte_range.start) && s.is_char_boundary(p.byte_range.end),
            "patch range {:?} not on char boundary",
            p.byte_range
        );
        s.replace_range(p.byte_range.clone(), &p.replacement);
    }
}

#[test]
fn non_interleaving_concurrent_inserts_at_same_position() {
    let (mut a, seed) = CrdtDoc::from_initial_text(1, "[]");
    let mut b = CrdtDoc::new(2);
    if let Some(op) = seed {
        b.apply_remote(op);
    }

    // Both type character-by-character concurrently inside `[]` at byte offset 1.
    let mut ops_a = Vec::new();
    let mut pos_a = 1usize;
    for ch in "hello".chars() {
        let s = ch.to_string();
        let (ops, _) = a.local_insert(pos_a, &s);
        pos_a += s.len();
        ops_a.extend(ops);
    }

    let mut ops_b = Vec::new();
    let mut pos_b = 1usize;
    for ch in "WORLD".chars() {
        let s = ch.to_string();
        let (ops, _) = b.local_insert(pos_b, &s);
        pos_b += s.len();
        ops_b.extend(ops);
    }

    for op in ops_b {
        a.apply_remote(op);
    }
    for op in ops_a {
        b.apply_remote(op);
    }

    let sa = a.to_string_content();
    let sb = b.to_string_content();
    assert_eq!(sa, sb, "replicas diverged: {sa:?} vs {sb:?}");
    assert!(
        sa == "[helloWORLD]" || sa == "[WORLDhello]",
        "expected non-interleaved merge, got: {sa:?}"
    );
}

#[test]
fn per_replica_undo_preserves_peer_edits() {
    let (mut a, seed) = CrdtDoc::from_initial_text(1, "start end");
    let mut b = CrdtDoc::new(2);
    if let Some(op) = seed {
        b.apply_remote(op);
    }

    let mut undo_a = CollabUndoManager::new();

    // A inserts "ALPHA " at offset 6.
    let (ops1, atoms1) = a.local_insert(6, "ALPHA ");
    undo_a.record_local_tx(atoms1, UndoKind::Discrete, 100);
    for op in ops1 {
        b.apply_remote(op);
    }
    assert_eq!(a.to_string_content(), "start ALPHA end");
    assert_eq!(b.to_string_content(), "start ALPHA end");

    // B concurrently inserts "BETA " right inside/after A's text.
    let (ops_b, _) = b.local_insert(12, "BETA ");
    for op in ops_b {
        a.apply_remote(op);
    }
    assert_eq!(a.to_string_content(), "start ALPHA BETA end");

    // A presses Ctrl+Z -> ONLY "ALPHA " disappears; "BETA " stays untouched!
    let (undo_ops, undo_patches, _) = undo_a.undo(&mut a).expect("undo should succeed");
    let mut mirror_a = "start ALPHA BETA end".to_string();
    apply_patches_to_string(&mut mirror_a, &undo_patches);
    assert_eq!(mirror_a, "start BETA end");
    assert_eq!(a.to_string_content(), "start BETA end");

    for op in undo_ops {
        b.apply_remote(op);
    }
    assert_eq!(b.to_string_content(), "start BETA end");

    // A presses Redo -> "ALPHA " returns without touching "BETA "!
    let (redo_ops, _, _) = undo_a.redo(&mut a).expect("redo should succeed");
    for op in redo_ops {
        b.apply_remote(op);
    }
    assert_eq!(a.to_string_content(), b.to_string_content());
    assert!(a.to_string_content().contains("ALPHA "));
    assert!(a.to_string_content().contains("BETA "));
}

#[test]
fn per_replica_undo_restores_deleted_text_near_peer_edit() {
    let (mut a, seed) = CrdtDoc::from_initial_text(1, "hello world!");
    let mut b = CrdtDoc::new(2);
    if let Some(op) = seed {
        b.apply_remote(op);
    }
    let mut undo_a = CollabUndoManager::new();

    // A deletes "world".
    let (del_ops, del_atoms) = a.local_delete(6..11);
    undo_a.record_local_tx(del_atoms, UndoKind::Discrete, 100);
    for op in del_ops {
        b.apply_remote(op);
    }
    assert_eq!(a.to_string_content(), "hello !");

    // B inserts "Rust" at offset 6.
    let (ins_b, _) = b.local_insert(6, "Rust");
    for op in ins_b {
        a.apply_remote(op);
    }
    assert_eq!(a.to_string_content(), "hello Rust!");

    // A undoes delete -> "world" comes back, "Rust" stays!
    let (undo_ops, _, _) = undo_a.undo(&mut a).expect("undo delete");
    for op in undo_ops {
        b.apply_remote(op);
    }
    let fa = a.to_string_content();
    assert_eq!(fa, b.to_string_content());
    assert!(fa.contains("world"));
    assert!(fa.contains("Rust"));
}

#[test]
fn crdt_anchor_stability_across_concurrent_utf8_edits() {
    let (mut a, seed) = CrdtDoc::from_initial_text(1, "你好OneText协作");
    let mut b = CrdtDoc::new(2);
    if let Some(op) = seed {
        b.apply_remote(op);
    }

    let one_start = "你好".len();
    let one_end = one_start + "OneText".len();
    let anchor_before_one = a.anchor_at(one_start, AnchorBias::Right);
    let anchor_after_one = a.anchor_at(one_end, AnchorBias::Left);

    // Concurrent insert before "OneText" and after "OneText".
    let (ops1, _) = b.local_insert(0, "🚀前缀 ");
    let (ops2, _) = b.local_insert(b.len_bytes(), " 后缀✨");
    for op in ops1.into_iter().chain(ops2) {
        a.apply_remote(op);
    }

    let s = a.to_string_content();
    let r_start = a.resolve_anchor(anchor_before_one);
    let r_end = a.resolve_anchor(anchor_after_one);
    assert_eq!(&s[r_start..r_end], "OneText");
    assert_eq!(b.resolve_anchor(anchor_before_one), r_start);
    assert_eq!(b.resolve_anchor(anchor_after_one), r_end);
}

#[test]
fn fuzz_100k_concurrent_out_of_order_duplicates_and_partitions() {
    const NUM_REPLICAS: usize = 4;
    const TOTAL_OPS: usize = 100_000;
    const SAMPLES: &[&str] = &[
        "a", "b", " ", "\n", "fn ", "let x = 1;", "中文", "协作", "🚀", "✨", "->", "TODO",
    ];

    let mut rng = Rng(0xC011_AB00_2026_1220);
    let initial = "OneText 实时协同文档内核\nLine 2\n";
    let (doc0, seed_op) = CrdtDoc::from_initial_text(1, initial);
    let mut docs = vec![doc0];
    let mut mirrors = vec![initial.to_string()];
    let mut inboxes: Vec<Vec<CrdtOp>> = vec![Vec::new(); NUM_REPLICAS];

    for r in 2..=NUM_REPLICAS as u64 {
        let mut d = CrdtDoc::new(r);
        let mut m = String::new();
        if let Some(ref sop) = seed_op {
            let patches = d.apply_remote(sop.clone());
            apply_patches_to_string(&mut m, &patches);
        }
        docs.push(d);
        mirrors.push(m);
    }

    for step in 0..TOTAL_OPS {
        let r = rng.range(NUM_REPLICAS);
        let cur_len = docs[r].len_bytes();

        // 60% local insert, 30% local delete, 10% skip to drain network
        let generated_ops = if cur_len == 0 || rng.bool_pct(62) {
            let off = floor_cb(&mirrors[r], rng.range(cur_len + 1));
            let text = SAMPLES[rng.range(SAMPLES.len())];
            let (ops, _) = docs[r].local_insert(off, text);
            mirrors[r].insert_str(off, text);
            ops
        } else if rng.bool_pct(85) {
            let a = floor_cb(&mirrors[r], rng.range(cur_len));
            let max_del = (cur_len - a).min(12);
            let b = floor_cb(&mirrors[r], a + 1 + rng.range(max_del));
            let range = if a < b { a..b } else { continue };
            let (ops, _) = docs[r].local_delete(range.clone());
            mirrors[r].replace_range(range, "");
            ops
        } else {
            Vec::new()
        };

        // Broadcast to all other replicas' inboxes (with 15% duplicate injection).
        for op in generated_ops {
            for (dst, inbox) in inboxes.iter_mut().enumerate() {
                if dst != r {
                    inbox.push(op.clone());
                    if rng.bool_pct(15) {
                        inbox.push(op.clone());
                    }
                }
            }
        }

        // Simulate partitions: periodically deliver shuffled random slices to a random peer.
        let deliver_now = (step % 7 == 0) || (step % 250 == 0);
        if deliver_now {
            let target = rng.range(NUM_REPLICAS);
            let deliver_count = if step % 250 == 0 {
                inboxes[target].len()
            } else {
                inboxes[target].len().min(6)
            };
            for _ in 0..deliver_count {
                if inboxes[target].is_empty() {
                    break;
                }
                let pick = rng.range(inboxes[target].len());
                let op = inboxes[target].swap_remove(pick);
                let patches = docs[target].apply_remote(op);
                apply_patches_to_string(&mut mirrors[target], &patches);
            }
        }

        // Periodically verify mirror matches full tree reconstruction AND cap runaway doc size.
        if step % 10_000 == 9_999 {
            // Drain all inboxes (reconnect merge) and verify 100% convergence.
            for dst in 0..NUM_REPLICAS {
                while let Some(op) = inboxes[dst].pop() {
                    let patches = docs[dst].apply_remote(op);
                    apply_patches_to_string(&mut mirrors[dst], &patches);
                }
                assert_eq!(
                    docs[dst].pending_count(),
                    0,
                    "replica {dst} has stranded pending ops at step {step}"
                );
                assert_eq!(
                    docs[dst].to_string_content(),
                    mirrors[dst],
                    "incremental patch mirror mismatch on replica {dst} at step {step}"
                );
            }
            let reference = docs[0].to_string_content();
            for (dst, d) in docs.iter().enumerate().skip(1) {
                assert_eq!(
                    d.to_string_content(),
                    reference,
                    "CONVERGENCE FAILURE between replica 0 and {dst} at step {step}"
                );
            }

            // Trim document if it grew very large so fuzz stays fast in debug mode.
            if docs[0].len_bytes() > 2_000 {
                let trim_end = floor_cb(&mirrors[0], 1_000);
                let (ops, _) = docs[0].local_delete(0..trim_end);
                mirrors[0].replace_range(0..trim_end, "");
                for op in ops {
                    for dst in 1..NUM_REPLICAS {
                        let patches = docs[dst].apply_remote(op.clone());
                        apply_patches_to_string(&mut mirrors[dst], &patches);
                    }
                }
            }
        }
    }

    // Final full drain & convergence assertion.
    for dst in 0..NUM_REPLICAS {
        while let Some(op) = inboxes[dst].pop() {
            let patches = docs[dst].apply_remote(op);
            apply_patches_to_string(&mut mirrors[dst], &patches);
        }
        assert_eq!(docs[dst].pending_count(), 0);
        assert_eq!(docs[dst].to_string_content(), mirrors[dst]);
    }

    let expected = docs[0].to_string_content();
    for (dst, d) in docs.iter().enumerate().skip(1) {
        assert_eq!(d.to_string_content(), expected, "final divergence on {dst}");
    }

    // Confirm ops_since delta sync on a brand-new late joiner converges 100%!
    let mut late_joiner = CrdtDoc::new(99);
    let delta = docs[0].ops_since(late_joiner.version_vector());
    assert!(!delta.is_empty());
    let mut late_mirror = String::new();
    let patches = late_joiner.apply_remote_batch(delta);
    apply_patches_to_string(&mut late_mirror, &patches);
    assert_eq!(late_joiner.pending_count(), 0);
    assert_eq!(late_joiner.to_string_content(), expected);
    assert_eq!(late_mirror, expected);
    assert_eq!(late_joiner.ops_since(docs[0].version_vector()).len(), 0);
    assert_ne!(docs[0].local_replica(), SEED_REPLICA);

    println!(
        "100k fuzz passed: final len={} bytes, op_log={} ops",
        expected.len(),
        docs[0].op_log().len()
    );
}

#[test]
fn iterative_traversal_no_stack_overflow_on_long_chain() {
    let mut doc = CrdtDoc::new(1);
    for pos in 0..10_000 {
        let (ops, _) = doc.local_insert(pos, "x");
        assert_eq!(ops.len(), 1);
    }
    assert_eq!(doc.len_bytes(), 10_000);
    assert_eq!(doc.to_string_content().len(), 10_000);
}
