//! M3 Real-Time Collaboration Modal (`WorkspaceModal::Collab`).
//!
//! Covers both pre-session Host/Join tabs with live UDP LAN discovery and active-session
//! management (invite links, knock approvals, online peer list, Follow Mode, role toggle, kick).

use onetext_gpu::{QuadInstance, RenderLayer, Rgba, TextShaper, TextStyle};
use onetext_workspace::{
    CollabConnectionStatus, CollabModalField, CollabModalTab, PeerRole, TAB_SPACES, Workspace,
};

use crate::icons::{VectorIcon, draw_icon};
use crate::theme::Theme;
use crate::ui_types::{Rect, TelemetryHud, UiAction, draw_pill_button};

#[allow(clippy::too_many_arguments)]
pub fn render_collab_modal(
    ws: &Workspace,
    tab: CollabModalTab,
    focused_field: CollabModalField,
    join_url: &str,
    passcode_input: &str,
    relay_url_input: &str,
    display_name_input: &str,
    feedback: Option<&str>,
    theme: &Theme,
    shaper: &mut TextShaper,
    ui_style: TextStyle,
    ui_bold: TextStyle,
    vw: f32,
    vh: f32,
    hud: &TelemetryHud,
    overlay: &mut RenderLayer,
    hit_regions: &mut Vec<(Rect, UiAction)>,
) {
    // Backdrop scrim closes modal on click outside
    overlay.bg_quads.push(QuadInstance::solid(
        0.0,
        0.0,
        vw,
        vh,
        Rgba::from_hex(0x04070D, 0.58),
    ));
    hit_regions.push((Rect::new(0.0, 0.0, vw, vh), UiAction::CloseModal));

    let bw = 620.0f32.min((vw - 32.0).max(320.0));
    let bh = 520.0f32.min((vh - 48.0).max(360.0));
    let bx = ((vw - bw) * 0.5).round();
    let by = ((vh - bh) * 0.45).round().max(16.0);

    overlay.bg_quads.push(QuadInstance::elevated(
        bx,
        by,
        bw,
        bh,
        12.0,
        theme.bg_elevated,
        1.0,
        theme.accent_border,
        22.0,
    ));
    // Eat clicks inside card
    hit_regions.push((Rect::new(bx, by, bw, bh), UiAction::ConsumeModalClick));

    // Header
    draw_icon(
        overlay,
        VectorIcon::Layers,
        bx + 18.0,
        by + 16.0,
        16.0,
        theme.accent,
    );
    shaper.shape_styled(
        "实时协作  (CRDT + E2EE 端到端加密)",
        ui_bold,
        bx + 42.0,
        by + 12.0,
        26.0,
        bx + 40.0,
        bx + bw - 60.0,
        TAB_SPACES,
        theme.fg_primary,
        &mut overlay.fg_mono_glyphs,
        &mut overlay.color_glyphs,
    );
    let _ = draw_pill_button(
        overlay,
        shaper,
        theme,
        ui_style,
        bx + bw - 16.0,
        by + 12.0,
        24.0,
        "×",
        false,
        hud.mouse_x,
        hud.mouse_y,
        UiAction::CloseModal,
        hit_regions,
    );
    overlay.bg_quads.push(QuadInstance::solid(
        bx + 14.0,
        by + 44.0,
        bw - 28.0,
        1.0,
        theme.border_hairline,
    ));

    let pad_x = bx + 18.0;
    let content_w = bw - 36.0;
    let mut y = by + 56.0;

    // Check whether active document already has an active collab session
    let active_collab = ws.active_doc().and_then(|d| d.collab.as_ref());

    if let Some(session) = active_collab {
        // ====================================================================
        // ACTIVE SESSION VIEW
        // ====================================================================
        let (status_txt, status_hex) = match &session.status {
            CollabConnectionStatus::Connected => ("已实时同步".to_string(), 0x34D399),
            CollabConnectionStatus::WaitingApproval => ("等待房主审批...".to_string(), 0x38BDF8),
            CollabConnectionStatus::Offline { pending_ops } => {
                (format!("离线暂存中 ({pending_ops} 条改动)"), 0xFBBF24)
            }
            CollabConnectionStatus::Reconnecting { attempt } => {
                (format!("正在重连 (#{attempt})..."), 0xFBBF24)
            }
            CollabConnectionStatus::Connecting => ("正在连接...".to_string(), 0x38BDF8),
            CollabConnectionStatus::Rejected(r) => (format!("已拒绝：{r}"), 0xF87171),
            CollabConnectionStatus::Closed(r) => (r.clone(), 0xF87171),
        };

        overlay.bg_quads.push(QuadInstance::rounded(
            pad_x,
            y,
            content_w,
            56.0,
            8.0,
            Rgba::from_hex(status_hex, 0.12),
            1.0,
            Rgba::from_hex(status_hex, 0.40),
        ));
        overlay.fg_quads.push(QuadInstance::rounded(
            pad_x + 12.0,
            y + 14.0,
            8.0,
            8.0,
            4.0,
            Rgba::from_hex(status_hex, 1.0),
            0.0,
            Rgba::TRANSPARENT,
        ));
        let line1 = format!("{}  ·  {}", session.room_title, status_txt);
        shaper.shape_styled(
            &line1,
            ui_bold,
            pad_x + 28.0,
            y + 6.0,
            22.0,
            pad_x + 26.0,
            pad_x + content_w - 12.0,
            TAB_SPACES,
            theme.fg_primary,
            &mut overlay.fg_mono_glyphs,
            &mut overlay.color_glyphs,
        );
        let e2ee_txt = if session.e2ee_enabled { "E2EE 加密已开启" } else { "未加密" };
        let mode_txt = if session.share_info.as_ref().is_some_and(|s| s.is_embedded_local) {
            "本机直连"
        } else {
            "中继服务器"
        };
        let line2 = format!(
            "身份: {}  ·  {e2ee_txt}  ·  模式: {mode_txt}  ·  在线: {} 人",
            session.role.display_label(),
            session.online_count()
        );
        shaper.shape_styled(
            &line2,
            ui_style,
            pad_x + 28.0,
            y + 30.0,
            20.0,
            pad_x + 26.0,
            pad_x + content_w - 12.0,
            TAB_SPACES,
            theme.fg_secondary,
            &mut overlay.fg_mono_glyphs,
            &mut overlay.color_glyphs,
        );
        y += 68.0;

        // Share / Session Control Buttons
        let mut bx_cur = pad_x;
        if session.is_owner() {
            bx_cur = draw_left_button(
                overlay,
                shaper,
                theme,
                ui_bold,
                bx_cur,
                y,
                28.0,
                "复制编辑链接",
                true,
                false,
                hud.mouse_x,
                hud.mouse_y,
                UiAction::CopyCollabLink { editable: true },
                hit_regions,
            ) + 8.0;
            bx_cur = draw_left_button(
                overlay,
                shaper,
                theme,
                ui_style,
                bx_cur,
                y,
                28.0,
                "复制只读链接",
                false,
                false,
                hud.mouse_x,
                hud.mouse_y,
                UiAction::CopyCollabLink { editable: false },
                hit_regions,
            ) + 8.0;
            bx_cur = draw_left_button(
                overlay,
                shaper,
                theme,
                ui_style,
                bx_cur,
                y,
                28.0,
                "重置链接",
                false,
                false,
                hud.mouse_x,
                hud.mouse_y,
                UiAction::RotateCollabTokens,
                hit_regions,
            ) + 8.0;
            let _ = draw_left_button(
                overlay,
                shaper,
                theme,
                ui_style,
                bx_cur,
                y,
                28.0,
                "关闭房间",
                false,
                true,
                hud.mouse_x,
                hud.mouse_y,
                UiAction::LeaveOrCloseCollab,
                hit_regions,
            );
        } else {
            let _ = draw_left_button(
                overlay,
                shaper,
                theme,
                ui_style,
                bx_cur,
                y,
                28.0,
                "退出协作 (保留副本)",
                false,
                true,
                hud.mouse_x,
                hud.mouse_y,
                UiAction::LeaveOrCloseCollab,
                hit_regions,
            );
        }
        y += 40.0;

        // Pending Knock Approvals (Owner only)
        if session.is_owner() && !session.pending_knocks.is_empty() {
            shaper.shape_styled(
                &format!("待审批加入申请 ({})", session.pending_knocks.len()),
                ui_bold,
                pad_x,
                y,
                22.0,
                pad_x,
                pad_x + content_w,
                TAB_SPACES,
                Rgba::from_hex(0xFBBF24, 1.0),
                &mut overlay.fg_mono_glyphs,
                &mut overlay.color_glyphs,
            );
            y += 24.0;
            for req in session.pending_knocks.iter().take(3) {
                overlay.bg_quads.push(QuadInstance::rounded(
                    pad_x,
                    y,
                    content_w,
                    34.0,
                    6.0,
                    Rgba::from_hex(0x2B2212, 0.85),
                    1.0,
                    Rgba::from_hex(0xFBBF24, 0.4),
                ));
                shaper.shape_styled(
                    &format!("{}  请求加入", req.display_name),
                    ui_style,
                    pad_x + 12.0,
                    y,
                    34.0,
                    pad_x + 10.0,
                    pad_x + content_w - 220.0,
                    TAB_SPACES,
                    theme.fg_primary,
                    &mut overlay.fg_mono_glyphs,
                    &mut overlay.color_glyphs,
                );
                let mut rx = pad_x + content_w - 8.0;
                rx = draw_pill_button(
                    overlay,
                    shaper,
                    theme,
                    ui_style,
                    rx,
                    y + 5.0,
                    24.0,
                    "拒绝",
                    false,
                    hud.mouse_x,
                    hud.mouse_y,
                    UiAction::DecideCollabKnock {
                        peer_id: req.peer_id,
                        grant: None,
                    },
                    hit_regions,
                ) - 6.0;
                rx = draw_pill_button(
                    overlay,
                    shaper,
                    theme,
                    ui_style,
                    rx,
                    y + 5.0,
                    24.0,
                    "允许只读",
                    false,
                    hud.mouse_x,
                    hud.mouse_y,
                    UiAction::DecideCollabKnock {
                        peer_id: req.peer_id,
                        grant: Some(PeerRole::Viewer),
                    },
                    hit_regions,
                ) - 6.0;
                let _ = draw_pill_button(
                    overlay,
                    shaper,
                    theme,
                    ui_bold,
                    rx,
                    y + 5.0,
                    24.0,
                    "允许编辑",
                    true,
                    hud.mouse_x,
                    hud.mouse_y,
                    UiAction::DecideCollabKnock {
                        peer_id: req.peer_id,
                        grant: Some(PeerRole::Editor),
                    },
                    hit_regions,
                );
                y += 40.0;
            }
            y += 6.0;
        }

        // Online Peers List
        shaper.shape_styled(
            "在线协作者",
            ui_bold,
            pad_x,
            y,
            22.0,
            pad_x,
            pad_x + content_w,
            TAB_SPACES,
            theme.fg_secondary,
            &mut overlay.fg_mono_glyphs,
            &mut overlay.color_glyphs,
        );
        y += 24.0;

        // Self row
        overlay.bg_quads.push(QuadInstance::rounded(
            pad_x,
            y,
            content_w,
            30.0,
            6.0,
            Rgba::from_hex(0x161D2B, 0.8),
            1.0,
            theme.border_hairline,
        ));
        overlay.fg_quads.push(QuadInstance::rounded(
            pad_x + 12.0,
            y + 11.0,
            8.0,
            8.0,
            4.0,
            theme.accent,
            0.0,
            Rgba::TRANSPARENT,
        ));
        shaper.shape_styled(
            &format!("{} (我)  ·  {}", session.display_name, session.role.display_label()),
            ui_style,
            pad_x + 28.0,
            y,
            30.0,
            pad_x + 26.0,
            pad_x + content_w - 12.0,
            TAB_SPACES,
            theme.fg_primary,
            &mut overlay.fg_mono_glyphs,
            &mut overlay.color_glyphs,
        );
        y += 36.0;

        let mut peers_sorted: Vec<_> = session.remote_peers.values().collect();
        peers_sorted.sort_by_key(|p| p.peer_id);
        let max_y = by + bh - 44.0;
        for peer in peers_sorted {
            if y + 34.0 > max_y {
                break;
            }
            overlay.bg_quads.push(QuadInstance::rounded(
                pad_x,
                y,
                content_w,
                32.0,
                6.0,
                Rgba::from_hex(0x131926, 0.85),
                1.0,
                theme.border_hairline,
            ));
            overlay.fg_quads.push(QuadInstance::rounded(
                pad_x + 12.0,
                y + 12.0,
                8.0,
                8.0,
                4.0,
                Rgba::from_hex(peer.color_hex, 1.0),
                0.0,
                Rgba::TRANSPARENT,
            ));
            shaper.shape_styled(
                &format!("{}  ·  {}", peer.display_name, peer.role.display_label()),
                ui_style,
                pad_x + 28.0,
                y,
                32.0,
                pad_x + 26.0,
                pad_x + content_w - 200.0,
                TAB_SPACES,
                theme.fg_primary,
                &mut overlay.fg_mono_glyphs,
                &mut overlay.color_glyphs,
            );

            let mut rx = pad_x + content_w - 8.0;
            if session.is_owner() {
                rx = draw_pill_button(
                    overlay,
                    shaper,
                    theme,
                    ui_style,
                    rx,
                    y + 4.0,
                    24.0,
                    "移出",
                    false,
                    hud.mouse_x,
                    hud.mouse_y,
                    UiAction::KickCollabPeer(peer.peer_id),
                    hit_regions,
                ) - 6.0;
                let next_role = if peer.role == PeerRole::Editor {
                    PeerRole::Viewer
                } else {
                    PeerRole::Editor
                };
                let role_btn = if next_role == PeerRole::Viewer {
                    "设为只读"
                } else {
                    "设为编辑"
                };
                rx = draw_pill_button(
                    overlay,
                    shaper,
                    theme,
                    ui_style,
                    rx,
                    y + 4.0,
                    24.0,
                    role_btn,
                    false,
                    hud.mouse_x,
                    hud.mouse_y,
                    UiAction::SetPeerRole {
                        peer_id: peer.peer_id,
                        role: next_role,
                    },
                    hit_regions,
                ) - 6.0;
            }
            let is_following = session.follow_peer_id == Some(peer.peer_id);
            let _ = draw_pill_button(
                overlay,
                shaper,
                theme,
                ui_style,
                rx,
                y + 4.0,
                24.0,
                if is_following { "取消跟随" } else { "跟随视角" },
                is_following,
                hud.mouse_x,
                hud.mouse_y,
                UiAction::ToggleFollowPeer(peer.peer_id),
                hit_regions,
            );
            y += 38.0;
        }
    } else {
        // ====================================================================
        // PRE-SESSION VIEW (Share / Join Tabs + LAN Discovery)
        // ====================================================================
        let mut tx = pad_x;
        tx = draw_left_button(
            overlay,
            shaper,
            theme,
            if tab == CollabModalTab::Share { ui_bold } else { ui_style },
            tx,
            y,
            28.0,
            "发起共享",
            tab == CollabModalTab::Share,
            false,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::SwitchCollabTab(CollabModalTab::Share),
            hit_regions,
        ) + 8.0;
        let _ = draw_left_button(
            overlay,
            shaper,
            theme,
            if tab == CollabModalTab::Join { ui_bold } else { ui_style },
            tx,
            y,
            28.0,
            "加入房间 / 局域网",
            tab == CollabModalTab::Join,
            false,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::SwitchCollabTab(CollabModalTab::Join),
            hit_regions,
        );
        y += 40.0;

        // Shared row: Display Name + Optional 6-digit Passcode
        let half_w = (content_w - 14.0) * 0.5;
        draw_collab_input(
            overlay,
            shaper,
            theme,
            ui_style,
            pad_x,
            y,
            half_w,
            "你的昵称",
            display_name_input,
            "例如 Alice",
            focused_field == CollabModalField::DisplayName,
            hud.cursor_visible,
            CollabModalField::DisplayName,
            hit_regions,
        );
        draw_collab_input(
            overlay,
            shaper,
            theme,
            ui_style,
            pad_x + half_w + 14.0,
            y,
            half_w,
            "房间口令 (可选，6位数字)",
            passcode_input,
            "留空则无需口令",
            focused_field == CollabModalField::Passcode,
            hud.cursor_visible,
            CollabModalField::Passcode,
            hit_regions,
        );
        y += 62.0;

        match tab {
            CollabModalTab::Share => {
                draw_collab_input(
                    overlay,
                    shaper,
                    theme,
                    ui_style,
                    pad_x,
                    y,
                    content_w,
                    "自定义中继服务器地址 (可选，留空 = 一键本机局域网/直连)",
                    relay_url_input,
                    "例如 ws://collab.example.com:18765",
                    focused_field == CollabModalField::RelayUrl,
                    hud.cursor_visible,
                    CollabModalField::RelayUrl,
                    hit_regions,
                );
                y += 66.0;

                // 3 Security & Discovery toggles
                y = draw_collab_toggle(
                    overlay,
                    shaper,
                    theme,
                    ui_style,
                    pad_x,
                    y,
                    content_w,
                    "局域网自动发现",
                    "允许同 Wi-Fi / 内网用户看到此房间标题（绝不广播密钥与正文）",
                    ws.collab.config.lan_discoverable,
                    hud.mouse_x,
                    hud.mouse_y,
                    UiAction::ToggleCollabLanDiscoverable,
                    hit_regions,
                );
                y = draw_collab_toggle(
                    overlay,
                    shaper,
                    theme,
                    ui_style,
                    pad_x,
                    y,
                    content_w,
                    "需房主审批 (敲门机制)",
                    "对方连入后须经你手动同意（可选给编辑/只读）才可查看文档",
                    ws.collab.config.require_approval,
                    hud.mouse_x,
                    hud.mouse_y,
                    UiAction::ToggleCollabRequireApproval,
                    hit_regions,
                );
                y = draw_collab_toggle(
                    overlay,
                    shaper,
                    theme,
                    ui_style,
                    pad_x,
                    y,
                    content_w,
                    "端到端加密 (ChaCha20-Poly1305 E2EE)",
                    "密钥仅保存在分享链接 #k= 片段中，中继服务器无法读取正文",
                    ws.collab.config.e2ee_enabled,
                    hud.mouse_x,
                    hud.mouse_y,
                    UiAction::ToggleCollabE2ee,
                    hit_regions,
                );
                y += 12.0;

                let mut bx_cur = pad_x;
                bx_cur = draw_left_button(
                    overlay,
                    shaper,
                    theme,
                    ui_bold,
                    bx_cur,
                    y,
                    32.0,
                    "一键本机共享当前文档",
                    true,
                    false,
                    hud.mouse_x,
                    hud.mouse_y,
                    UiAction::StartLocalCollabHost,
                    hit_regions,
                ) + 10.0;
                let _ = draw_left_button(
                    overlay,
                    shaper,
                    theme,
                    ui_style,
                    bx_cur,
                    y,
                    32.0,
                    "通过中继服务器共享",
                    false,
                    false,
                    hud.mouse_x,
                    hud.mouse_y,
                    UiAction::StartRelayCollabHost,
                    hit_regions,
                );
            }
            CollabModalTab::Join => {
                draw_collab_input(
                    overlay,
                    shaper,
                    theme,
                    ui_style,
                    pad_x,
                    y,
                    content_w - 110.0,
                    "协作分享链接 (支持 Ctrl+V 粘贴)",
                    join_url,
                    "onetext://host:port/r/<room>?t=<token>#k=<key>",
                    focused_field == CollabModalField::JoinUrl,
                    hud.cursor_visible,
                    CollabModalField::JoinUrl,
                    hit_regions,
                );
                let _ = draw_left_button(
                    overlay,
                    shaper,
                    theme,
                    ui_bold,
                    pad_x + content_w - 100.0,
                    y + 20.0,
                    32.0,
                    "加入房间",
                    true,
                    false,
                    hud.mouse_x,
                    hud.mouse_y,
                    UiAction::JoinCollabByUrl,
                    hit_regions,
                );
                y += 66.0;

                shaper.shape_styled(
                    &format!("附近局域网房间 ({})", ws.collab.discovered_rooms.len()),
                    ui_bold,
                    pad_x,
                    y,
                    22.0,
                    pad_x,
                    pad_x + content_w,
                    TAB_SPACES,
                    theme.fg_secondary,
                    &mut overlay.fg_mono_glyphs,
                    &mut overlay.color_glyphs,
                );
                y += 26.0;

                if ws.collab.discovered_rooms.is_empty() {
                    overlay.bg_quads.push(QuadInstance::rounded(
                        pad_x,
                        y,
                        content_w,
                        68.0,
                        8.0,
                        Rgba::from_hex(0x131926, 0.72),
                        1.0,
                        theme.border_hairline,
                    ));
                    shaper.shape_styled(
                        "正在自动扫描局域网共享文档 (UDP 18766)...",
                        ui_style,
                        pad_x + 16.0,
                        y + 14.0,
                        20.0,
                        pad_x + 12.0,
                        pad_x + content_w - 12.0,
                        TAB_SPACES,
                        theme.fg_muted,
                        &mut overlay.fg_mono_glyphs,
                        &mut overlay.color_glyphs,
                    );
                    shaper.shape_styled(
                        "若办公网屏蔽广播，可直接在上方粘贴 onetext:// 分享链接直连。",
                        ui_style,
                        pad_x + 16.0,
                        y + 36.0,
                        20.0,
                        pad_x + 12.0,
                        pad_x + content_w - 12.0,
                        TAB_SPACES,
                        theme.fg_muted,
                        &mut overlay.fg_mono_glyphs,
                        &mut overlay.color_glyphs,
                    );
                } else {
                    let max_y = by + bh - 44.0;
                    for room in &ws.collab.discovered_rooms {
                        if y + 46.0 > max_y {
                            break;
                        }
                        overlay.bg_quads.push(QuadInstance::rounded(
                            pad_x,
                            y,
                            content_w,
                            44.0,
                            7.0,
                            Rgba::from_hex(0x151D2C, 0.90),
                            1.0,
                            theme.border_hairline,
                        ));
                        let lock_tag = match (room.requires_passcode, room.requires_approval) {
                            (true, true) => " · 口令+审批",
                            (true, false) => " · 需口令",
                            (false, true) => " · 需审批",
                            (false, false) => "",
                        };
                        shaper.shape_styled(
                            &format!("{}{lock_tag}", room.title),
                            ui_bold,
                            pad_x + 12.0,
                            y + 5.0,
                            18.0,
                            pad_x + 10.0,
                            pad_x + content_w - 104.0,
                            TAB_SPACES,
                            theme.fg_primary,
                            &mut overlay.fg_mono_glyphs,
                            &mut overlay.color_glyphs,
                        );
                        shaper.shape_styled(
                            &format!("房主: {}  ·  {}", room.host_name, room.addr),
                            ui_style,
                            pad_x + 12.0,
                            y + 23.0,
                            16.0,
                            pad_x + 10.0,
                            pad_x + content_w - 104.0,
                            TAB_SPACES,
                            theme.fg_muted,
                            &mut overlay.fg_mono_glyphs,
                            &mut overlay.color_glyphs,
                        );
                        let _ = draw_pill_button(
                            overlay,
                            shaper,
                            theme,
                            ui_bold,
                            pad_x + content_w - 10.0,
                            y + 10.0,
                            24.0,
                            "申请加入",
                            true,
                            hud.mouse_x,
                            hud.mouse_y,
                            UiAction::JoinCollabLanRoom {
                                addr: room.addr.clone(),
                                room_id: room.room_id.clone(),
                                title: room.title.clone(),
                            },
                            hit_regions,
                        );
                        y += 50.0;
                    }
                }
            }
        }
    }

    // Footer feedback / security hint
    let footer_y = by + bh - 34.0;
    overlay.bg_quads.push(QuadInstance::solid(
        bx + 14.0,
        footer_y - 6.0,
        bw - 28.0,
        1.0,
        theme.border_hairline,
    ));
    let (msg, fg) = if let Some(fb) = feedback {
        (fb, Rgba::from_hex(0xF87171, 1.0))
    } else {
        (
            "安全隔离：仅共享当前文档内存缓冲区，协作者无法访问你的本地目录、文件或终端。",
            theme.fg_muted,
        )
    };
    shaper.shape_styled(
        msg,
        ui_style,
        pad_x,
        footer_y,
        24.0,
        pad_x,
        pad_x + content_w,
        TAB_SPACES,
        fg,
        &mut overlay.fg_mono_glyphs,
        &mut overlay.color_glyphs,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_collab_input(
    overlay: &mut RenderLayer,
    shaper: &mut TextShaper,
    theme: &Theme,
    ui_style: TextStyle,
    x: f32,
    y: f32,
    w: f32,
    label: &str,
    value: &str,
    placeholder: &str,
    focused: bool,
    cursor_visible: bool,
    field: CollabModalField,
    hit_regions: &mut Vec<(Rect, UiAction)>,
) {
    shaper.shape_styled(
        label,
        ui_style,
        x,
        y,
        18.0,
        x,
        x + w,
        TAB_SPACES,
        theme.fg_secondary,
        &mut overlay.fg_mono_glyphs,
        &mut overlay.color_glyphs,
    );
    let box_rect = Rect::new(x, y + 20.0, w, 32.0);
    overlay.bg_quads.push(QuadInstance::rounded(
        box_rect.x,
        box_rect.y,
        box_rect.w,
        box_rect.h,
        6.0,
        Rgba::from_hex(0x0D121D, 1.0),
        1.0,
        if focused {
            theme.accent_border
        } else {
            theme.border_hairline
        },
    ));
    let shown = if value.is_empty() { placeholder } else { value };
    let pen_x = shaper.shape_styled(
        shown,
        ui_style,
        box_rect.x + 10.0,
        box_rect.y,
        box_rect.h,
        box_rect.x + 8.0,
        box_rect.x + box_rect.w - 10.0,
        TAB_SPACES,
        if value.is_empty() {
            theme.fg_muted
        } else {
            theme.fg_primary
        },
        &mut overlay.fg_mono_glyphs,
        &mut overlay.color_glyphs,
    );
    if focused && cursor_visible {
        let cx = if value.is_empty() {
            box_rect.x + 10.0
        } else {
            pen_x.min(box_rect.x + box_rect.w - 8.0)
        };
        overlay.fg_quads.push(QuadInstance::solid(
            cx.round(),
            box_rect.y + 7.0,
            2.0,
            18.0,
            theme.accent,
        ));
    }
    hit_regions.push((box_rect, UiAction::FocusCollabField(field)));
}

#[allow(clippy::too_many_arguments)]
fn draw_collab_toggle(
    overlay: &mut RenderLayer,
    shaper: &mut TextShaper,
    theme: &Theme,
    ui_style: TextStyle,
    x: f32,
    y: f32,
    w: f32,
    title: &str,
    subtitle: &str,
    enabled: bool,
    mx: f32,
    my: f32,
    action: UiAction,
    hit_regions: &mut Vec<(Rect, UiAction)>,
) -> f32 {
    let rect = Rect::new(x, y, w, 42.0);
    let hov = rect.contains(mx, my);
    overlay.bg_quads.push(QuadInstance::rounded(
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        7.0,
        if hov {
            theme.bg_hover
        } else {
            Rgba::from_hex(0x131926, 0.72)
        },
        1.0,
        theme.border_hairline,
    ));
    shaper.shape_styled(
        title,
        ui_style,
        x + 12.0,
        y + 4.0,
        18.0,
        x + 10.0,
        x + w - 64.0,
        TAB_SPACES,
        theme.fg_primary,
        &mut overlay.fg_mono_glyphs,
        &mut overlay.color_glyphs,
    );
    shaper.shape_styled(
        subtitle,
        ui_style,
        x + 12.0,
        y + 22.0,
        16.0,
        x + 10.0,
        x + w - 64.0,
        TAB_SPACES,
        theme.fg_muted,
        &mut overlay.fg_mono_glyphs,
        &mut overlay.color_glyphs,
    );

    // Pill switch
    let sw_w = 38.0;
    let sw_h = 20.0;
    let sw_x = x + w - sw_w - 12.0;
    let sw_y = y + 11.0;
    overlay.bg_quads.push(QuadInstance::rounded(
        sw_x,
        sw_y,
        sw_w,
        sw_h,
        10.0,
        if enabled {
            Rgba::from_hex(0x34D399, 0.85)
        } else {
            Rgba::from_hex(0x334155, 0.90)
        },
        0.0,
        Rgba::TRANSPARENT,
    ));
    let knob_x = if enabled { sw_x + sw_w - 18.0 } else { sw_x + 2.0 };
    overlay.fg_quads.push(QuadInstance::rounded(
        knob_x,
        sw_y + 2.0,
        16.0,
        16.0,
        8.0,
        Rgba::from_hex(0xF8FAFC, 1.0),
        0.0,
        Rgba::TRANSPARENT,
    ));
    hit_regions.push((rect, action));
    y + 48.0
}

#[allow(clippy::too_many_arguments)]
fn draw_left_button(
    overlay: &mut RenderLayer,
    shaper: &mut TextShaper,
    theme: &Theme,
    style: TextStyle,
    x: f32,
    y: f32,
    h: f32,
    label: &str,
    primary: bool,
    danger: bool,
    mx: f32,
    my: f32,
    action: UiAction,
    hit_regions: &mut Vec<(Rect, UiAction)>,
) -> f32 {
    let tw = shaper.x_offset_for_styled_byte(label, style, label.len(), TAB_SPACES);
    let w = (tw + 22.0).ceil();
    let rect = Rect::new(x, y, w, h);
    let hov = rect.contains(mx, my);
    let (bg, border, fg) = if danger {
        (
            if hov {
                Rgba::from_hex(0x5C1D24, 1.0)
            } else {
                theme.danger_bg
            },
            theme.danger,
            theme.danger,
        )
    } else if primary {
        (
            if hov {
                Rgba::from_hex(0x1E3F63, 1.0)
            } else {
                theme.accent_bg
            },
            theme.accent_border,
            theme.accent,
        )
    } else {
        (
            if hov {
                theme.bg_hover
            } else {
                Rgba::from_hex(0x182030, 0.90)
            },
            theme.border_hairline,
            theme.fg_primary,
        )
    };
    overlay.bg_quads.push(QuadInstance::rounded(
        rect.x, rect.y, rect.w, rect.h, 6.0, bg, 1.0, border,
    ));
    shaper.shape_styled(
        label,
        style,
        rect.x + 11.0,
        rect.y,
        rect.h,
        rect.x,
        rect.x + rect.w,
        TAB_SPACES,
        fg,
        &mut overlay.fg_mono_glyphs,
        &mut overlay.color_glyphs,
    );
    hit_regions.push((rect, action));
    x + w
}
