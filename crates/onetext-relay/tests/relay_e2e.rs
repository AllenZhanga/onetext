use std::fs;
use std::thread;
use std::time::{Duration, Instant};

use onetext_crdt::CrdtDoc;
use onetext_relay::{
    ClientMsg, CollabClientConfig, CollabClientEvent, CollabClientHandle, CollabConnectionStatus,
    CollabStartMode, EmbeddedRelayHandle, PeerRole, RelayServerConfig, RoomKey, ServerMsg,
    WireOpEnvelope, WsFrame, connect_ws, default_transport,
};

fn wait_until<T, F: FnMut() -> Option<T>>(label: &str, timeout_ms: u64, mut f: F) -> T {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    while Instant::now() < deadline {
        if let Some(v) = f() {
            return v;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out after {timeout_ms}ms waiting for: {label}");
}

fn start_server() -> EmbeddedRelayHandle {
    EmbeddedRelayHandle::start(RelayServerConfig {
        bind_addr: "127.0.0.1:0".into(),
        data_dir: None,
        max_rooms: 16,
    })
    .unwrap()
}

fn host_room(
    addr: &str,
    doc: &CrdtDoc,
    seed_op: Option<onetext_crdt::CrdtOp>,
    key: Option<RoomKey>,
    require_approval: bool,
    passcode: Option<String>,
) -> (CollabClientHandle, String, String, String) {
    let client = CollabClientHandle::spawn(CollabClientConfig {
        addr: addr.to_string(),
        display_name: "Alice".into(),
        replica_id: doc.local_replica(),
        color_hex: 0x38BDF8,
        e2ee_key: key.clone(),
        wal_dir: None,
        hydrate_from_zero: false,
        transport: default_transport(),
        mode: CollabStartMode::HostNewRoom {
            title: "会议记录.md".into(),
            require_approval,
            passcode,
            e2ee_enabled: key.is_some(),
            initial_seed_op: seed_op,
        },
        wakeup: None,
    });

    let (room_id, edit_tok, view_tok) = wait_until("RoomCreated", 3000, || {
        for ev in client.poll_events() {
            if let CollabClientEvent::RoomCreated {
                room_id,
                edit_token,
                view_token,
                ..
            } = ev
            {
                return Some((room_id, edit_token, view_token));
            }
        }
        None
    });

    (client, room_id, edit_tok, view_tok)
}

#[test]
fn e2e_two_clients_concurrent_e2ee_and_zero_plaintext_on_relay() {
    let srv = start_server();
    let addr = srv.local_addr().to_string();
    let key = RoomKey::generate();

    let (mut doc_a, seed) = CrdtDoc::from_initial_text(11, "TOP_SECRET_INIT\n");
    let (client_a, room_id, edit_tok, _view_tok) =
        host_room(&addr, &doc_a, seed, Some(key.clone()), false, None);

    let mut doc_b = CrdtDoc::new(22);
    let client_b = CollabClientHandle::spawn(CollabClientConfig {
        addr: addr.clone(),
        display_name: "Bob".into(),
        replica_id: doc_b.local_replica(),
        color_hex: 0x34D399,
        e2ee_key: Some(key),
        wal_dir: None,
        hydrate_from_zero: false,
        transport: default_transport(),
        mode: CollabStartMode::JoinRoom {
            room_id: room_id.clone(),
            token: edit_tok,
            passcode: None,
        },
        wakeup: None,
    });

    wait_until("Bob initial sync", 3000, || {
        for ev in client_b.poll_events() {
            if let CollabClientEvent::RemoteOps(ops) = ev {
                doc_b.apply_remote_batch(ops);
            }
        }
        (doc_b.to_string_content() == "TOP_SECRET_INIT\n").then_some(())
    });

    // Concurrent edits from A and B!
    let (ops_a, _) = doc_a.local_insert(doc_a.len_bytes(), "ALICE_PRIVATE_NOTE ");
    let (ops_b, _) = doc_b.local_insert(0, "BOB_SECRET_HEADER ");
    client_a.push_ops(ops_a);
    client_b.push_ops(ops_b);

    wait_until("A and B convergence", 3000, || {
        for ev in client_a.poll_events() {
            if let CollabClientEvent::RemoteOps(ops) = ev {
                doc_a.apply_remote_batch(ops);
            }
        }
        for ev in client_b.poll_events() {
            if let CollabClientEvent::RemoteOps(ops) = ev {
                doc_b.apply_remote_batch(ops);
            }
        }
        let sa = doc_a.to_string_content();
        let sb = doc_b.to_string_content();
        (sa == sb && sa.contains("ALICE_PRIVATE_NOTE") && sa.contains("BOB_SECRET_HEADER"))
            .then_some(())
    });

    // Relay server raw room log MUST NOT contain any plaintext!
    let raw_json = srv.debug_raw_room_log_json(&room_id).unwrap();
    assert!(!raw_json.contains("TOP_SECRET_INIT"));
    assert!(!raw_json.contains("ALICE_PRIVATE_NOTE"));
    assert!(!raw_json.contains("BOB_SECRET_HEADER"));
    assert!(raw_json.contains("Sealed"));
}

#[test]
fn e2e_viewer_write_is_rejected_server_side() {
    let srv = start_server();
    let addr = srv.local_addr().to_string();

    let (mut doc_a, seed) = CrdtDoc::from_initial_text(1, "READONLY_GUARD");
    let (client_a, room_id, _edit_tok, view_tok) =
        host_room(&addr, &doc_a, seed, None, false, None);

    // Connect directly over raw WebSocket as a rogue Viewer attempting to bypass client guards!
    let (mut r, mut w) = connect_ws(&addr, "/ws", Duration::from_secs(3)).unwrap();
    let hello = ClientMsg::Hello {
        room_id,
        token: view_tok,
        passcode: None,
        display_name: "RogueViewer".into(),
        replica_id: 2,
        color_hex: 0xFBBF24,
        last_server_seq: 0,
    };
    w.send_text(&serde_json::to_string(&hello).unwrap()).unwrap();

    // Receive Welcome as Viewer.
    let mut got_welcome = false;
    while let Ok(WsFrame::Text(txt)) = r.read_frame() {
        let msg: ServerMsg = serde_json::from_str(&txt).unwrap();
        if let ServerMsg::Welcome { role, .. } = msg {
            assert_eq!(role, PeerRole::Viewer);
            got_welcome = true;
            break;
        }
    }
    assert!(got_welcome);

    // Attempt forbidden PushOps directly at the protocol layer.
    let mut doc_v = CrdtDoc::new(2);
    let (evil_ops, _) = doc_v.local_insert(0, "HACKED_");
    let push = ClientMsg::PushOps {
        envelopes: evil_ops.into_iter().map(WireOpEnvelope::Plain).collect(),
    };
    w.send_text(&serde_json::to_string(&push).unwrap()).unwrap();

    let err_msg = match r.read_frame().unwrap() {
        WsFrame::Text(txt) => match serde_json::from_str::<ServerMsg>(&txt).unwrap() {
            ServerMsg::Error { message } => message,
            other => panic!("expected server Error rejecting Viewer write, got {other:?}"),
        },
        other => panic!("expected text frame, got {other:?}"),
    };
    assert!(err_msg.contains("只读"), "unexpected error: {err_msg}");

    thread::sleep(Duration::from_millis(80));
    for ev in client_a.poll_events() {
        if let CollabClientEvent::RemoteOps(ops) = ev {
            doc_a.apply_remote_batch(ops);
        }
    }
    assert_eq!(doc_a.to_string_content(), "READONLY_GUARD");
}

#[test]
fn e2e_knock_to_join_approval_and_e2ee_key_delivery() {
    let srv = start_server();
    let addr = srv.local_addr().to_string();
    let key = RoomKey::generate();

    let (doc_a, seed) = CrdtDoc::from_initial_text(1, "KNOCK_PROTECTED");
    let (client_a, room_id, _edit_tok, _view_tok) =
        host_room(&addr, &doc_a, seed, Some(key), true, None);

    // Guest joins via LAN knock (no token, no key yet!).
    let mut doc_g = CrdtDoc::new(3);
    let client_g = CollabClientHandle::spawn(CollabClientConfig {
        addr,
        display_name: "Charlie".into(),
        replica_id: doc_g.local_replica(),
        color_hex: 0xA78BFA,
        e2ee_key: None,
        wal_dir: None,
        hydrate_from_zero: false,
        transport: default_transport(),
        mode: CollabStartMode::JoinRoom {
            room_id,
            token: "lan-knock".into(),
            passcode: None,
        },
        wakeup: None,
    });

    // Guest must enter WaitingApproval and receive ZERO ops.
    wait_until("WaitingApproval", 3000, || {
        for ev in client_g.poll_events() {
            if let CollabClientEvent::RemoteOps(_) = ev {
                panic!("pending guest received ops before owner approval!");
            }
            if let CollabClientEvent::StatusChanged(CollabConnectionStatus::WaitingApproval) = ev {
                return Some(());
            }
        }
        None
    });

    // Owner sees KnockRequest and approves as Editor.
    let knock_id = wait_until("KnockRequest", 3000, || {
        for ev in client_a.poll_events() {
            if let CollabClientEvent::KnockRequest(req) = ev {
                return Some(req.peer_id);
            }
        }
        None
    });
    client_a.decide_knock(knock_id, Some(PeerRole::Editor));

    // Guest receives E2EE key and syncs plaintext document cleanly!
    wait_until("Guest post-approval sync", 3000, || {
        for ev in client_g.poll_events() {
            if let CollabClientEvent::RemoteOps(ops) = ev {
                doc_g.apply_remote_batch(ops);
            }
        }
        (doc_g.to_string_content() == "KNOCK_PROTECTED").then_some(())
    });
}

#[test]
fn e2e_offline_disconnect_and_reconnect_delta_sync() {
    let wal_dir = std::env::temp_dir().join(format!("onetext_e2e_wal_{}", std::process::id()));
    let _ = fs::remove_dir_all(&wal_dir);

    let srv = start_server();
    let addr = srv.local_addr().to_string();

    let (mut doc_a, seed) = CrdtDoc::from_initial_text(1, "BASE ");
    let (client_a, room_id, edit_tok, _view_tok) =
        host_room(&addr, &doc_a, seed, None, false, None);

    // Bob connects, syncs BASE, then disconnects cleanly (simulating network loss).
    let mut doc_b = CrdtDoc::new(2);
    {
        let client_b1 = CollabClientHandle::spawn(CollabClientConfig {
            addr: addr.clone(),
            display_name: "Bob".into(),
            replica_id: doc_b.local_replica(),
            color_hex: 0x34D399,
            e2ee_key: None,
            wal_dir: Some(wal_dir.clone()),
        hydrate_from_zero: false,
        transport: default_transport(),
            mode: CollabStartMode::JoinRoom {
                room_id: room_id.clone(),
                token: edit_tok.clone(),
                passcode: None,
            },
            wakeup: None,
        });
        wait_until("Bob initial sync", 3000, || {
            for ev in client_b1.poll_events() {
                if let CollabClientEvent::RemoteOps(ops) = ev {
                    doc_b.apply_remote_batch(ops);
                }
            }
            (doc_b.to_string_content() == "BASE ").then_some(())
        });
        client_b1.leave();
    }

    // While Bob is offline: Alice edits AND Bob edits offline (persisted to WAL!).
    let (ops_a, _) = doc_a.local_insert(doc_a.len_bytes(), "ALICE_ONLINE ");
    client_a.push_ops(ops_a);

    let (ops_b_offline, _) = doc_b.local_insert(doc_b.len_bytes(), "BOB_OFFLINE");
    let wal = onetext_relay::CollabWal::open(&wal_dir, &room_id).unwrap();
    wal.append_pending(&ops_b_offline).unwrap();

    thread::sleep(Duration::from_millis(80));

    // Bob reconnects using the same WAL -> receives Alice's missed op AND uploads offline op!
    let client_b2 = CollabClientHandle::spawn(CollabClientConfig {
        addr,
        display_name: "Bob".into(),
        replica_id: doc_b.local_replica(),
        color_hex: 0x34D399,
        e2ee_key: None,
        wal_dir: Some(wal_dir.clone()),
        hydrate_from_zero: false,
        transport: default_transport(),
        mode: CollabStartMode::JoinRoom {
            room_id,
            token: edit_tok,
            passcode: None,
        },
        wakeup: None,
    });

    wait_until("Offline reconnect delta convergence", 3000, || {
        for ev in client_a.poll_events() {
            if let CollabClientEvent::RemoteOps(ops) = ev {
                doc_a.apply_remote_batch(ops);
            }
        }
        for ev in client_b2.poll_events() {
            if let CollabClientEvent::RemoteOps(ops) = ev {
                doc_b.apply_remote_batch(ops);
            }
        }
        let sa = doc_a.to_string_content();
        let sb = doc_b.to_string_content();
        (sa == sb && sa.contains("ALICE_ONLINE") && sa.contains("BOB_OFFLINE")).then_some(())
    });

    let _ = fs::remove_dir_all(&wal_dir);
}

#[test]
fn e2e_token_rotation_and_kick_peer() {
    let srv = start_server();
    let addr = srv.local_addr().to_string();

    let (doc_a, seed) = CrdtDoc::from_initial_text(1, "HELLO");
    let (client_a, room_id, old_edit_tok, _view_tok) =
        host_room(&addr, &doc_a, seed, None, false, None);

    let client_b = CollabClientHandle::spawn(CollabClientConfig {
        addr: addr.clone(),
        display_name: "Bob".into(),
        replica_id: 2,
        color_hex: 0x34D399,
        e2ee_key: None,
        wal_dir: None,
        hydrate_from_zero: false,
        transport: default_transport(),
        mode: CollabStartMode::JoinRoom {
            room_id: room_id.clone(),
            token: old_edit_tok.clone(),
            passcode: None,
        },
        wakeup: None,
    });

    let bob_peer_id = wait_until("Bob Welcome peer_id", 3000, || {
        for ev in client_b.poll_events() {
            if let CollabClientEvent::Welcome { peer_id, .. } = ev {
                return Some(peer_id);
            }
        }
        None
    });

    // Owner kicks Bob.
    client_a.kick_peer(bob_peer_id);
    wait_until("Bob Kicked", 3000, || {
        for ev in client_b.poll_events() {
            if let CollabClientEvent::StatusChanged(CollabConnectionStatus::Rejected(reason)) = ev {
                assert!(reason.contains("移出"), "unexpected kick reason: {reason}");
                return Some(());
            }
        }
        None
    });

    // Owner rotates tokens -> old edit token must now be rejected!
    client_a.rotate_tokens();
    let new_edit_tok = wait_until("TokensRotated", 3000, || {
        for ev in client_a.poll_events() {
            if let CollabClientEvent::TokensRotated { edit_token, .. } = ev {
                return Some(edit_token);
            }
        }
        None
    });
    assert_ne!(new_edit_tok, old_edit_tok);

    let client_c = CollabClientHandle::spawn(CollabClientConfig {
        addr,
        display_name: "OldLink".into(),
        replica_id: 3,
        color_hex: 0xF87171,
        e2ee_key: None,
        wal_dir: None,
        hydrate_from_zero: false,
        transport: default_transport(),
        mode: CollabStartMode::JoinRoom {
            room_id,
            token: old_edit_tok,
            passcode: None,
        },
        wakeup: None,
    });
    wait_until("OldLink Rejected", 3000, || {
        for ev in client_c.poll_events() {
            if let CollabClientEvent::StatusChanged(CollabConnectionStatus::Rejected(reason)) = ev {
                assert!(reason.contains("令牌无效"), "unexpected reject reason: {reason}");
                return Some(());
            }
        }
        None
    });
}

#[test]
fn e2e_fresh_guest_hydrates_even_with_existing_wal() {
    let wal_dir = std::env::temp_dir().join(format!("onetext_e2e_hydrate_{}", std::process::id()));
    let _ = fs::remove_dir_all(&wal_dir);

    let srv = start_server();
    let addr = srv.local_addr().to_string();

    let (doc_a, seed) = CrdtDoc::from_initial_text(1, "FULL_HISTORY_TEXT");
    let (client_a, room_id, edit_tok, _view_tok) =
        host_room(&addr, &doc_a, seed, None, false, None);

    // Pre-populate stale WAL server_seq = 999 (simulating a previously closed tab for the same room).
    let wal = onetext_relay::CollabWal::open(&wal_dir, &room_id).unwrap();
    wal.record_server_seq(999).unwrap();

    // Fresh empty guest with `hydrate_from_zero: true` MUST still receive FULL_HISTORY_TEXT!
    let mut doc_g = CrdtDoc::new(2);
    let client_g = CollabClientHandle::spawn(CollabClientConfig {
        addr,
        display_name: "FreshGuest".into(),
        replica_id: doc_g.local_replica(),
        color_hex: 0x38BDF8,
        e2ee_key: None,
        wal_dir: Some(wal_dir.clone()),
        hydrate_from_zero: true,
        transport: default_transport(),
        mode: CollabStartMode::JoinRoom {
            room_id,
            token: edit_tok,
            passcode: None,
        },
        wakeup: None,
    });

    wait_until("Fresh guest full hydration", 3000, || {
        for ev in client_g.poll_events() {
            if let CollabClientEvent::RemoteOps(ops) = ev {
                doc_g.apply_remote_batch(ops);
            }
        }
        (doc_g.to_string_content() == "FULL_HISTORY_TEXT").then_some(())
    });

    drop(client_a);
    let _ = fs::remove_dir_all(&wal_dir);
}

#[test]
fn e2e_wrong_or_missing_e2ee_key_is_rejected() {
    let srv = start_server();
    let addr = srv.local_addr().to_string();
    let real_key = RoomKey::generate();
    let wrong_key = RoomKey::generate();

    let (doc_a, seed) = CrdtDoc::from_initial_text(1, "CONFIDENTIAL");
    let (client_a, room_id, edit_tok, _view_tok) =
        host_room(&addr, &doc_a, seed, Some(real_key), false, None);

    // 1. Missing `#k=` key must be rejected immediately.
    let client_missing = CollabClientHandle::spawn(CollabClientConfig {
        addr: addr.clone(),
        display_name: "NoKey".into(),
        replica_id: 2,
        color_hex: 0xFBBF24,
        e2ee_key: None,
        wal_dir: None,
        hydrate_from_zero: true,
        transport: default_transport(),
        mode: CollabStartMode::JoinRoom {
            room_id: room_id.clone(),
            token: edit_tok.clone(),
            passcode: None,
        },
        wakeup: None,
    });
    wait_until("Missing E2EE key rejected", 3000, || {
        for ev in client_missing.poll_events() {
            if let CollabClientEvent::StatusChanged(CollabConnectionStatus::Rejected(reason)) = ev {
                assert!(reason.contains("缺少 #k="), "unexpected reason: {reason}");
                return Some(());
            }
        }
        None
    });

    // 2. Wrong `#k=` key must fail AEAD decryption and reject cleanly.
    let client_wrong = CollabClientHandle::spawn(CollabClientConfig {
        addr,
        display_name: "WrongKey".into(),
        replica_id: 3,
        color_hex: 0xF87171,
        e2ee_key: Some(wrong_key),
        wal_dir: None,
        hydrate_from_zero: true,
        transport: default_transport(),
        mode: CollabStartMode::JoinRoom {
            room_id,
            token: edit_tok,
            passcode: None,
        },
        wakeup: None,
    });
    wait_until("Wrong E2EE key rejected", 3000, || {
        for ev in client_wrong.poll_events() {
            if let CollabClientEvent::StatusChanged(CollabConnectionStatus::Rejected(reason)) = ev {
                assert!(reason.contains("错误"), "unexpected reason: {reason}");
                return Some(());
            }
        }
        None
    });

    drop(client_a);
}
