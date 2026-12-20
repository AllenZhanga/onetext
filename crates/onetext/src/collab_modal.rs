//! M3 Real-Time Collaboration Modal (`WorkspaceModal::Collab`), built declaratively on `ui_layout`.

use onetext_gpu::{QuadInstance, RenderLayer, Rgba, TextShaper, TextStyle};
use onetext_workspace::{
    CollabConnectionStatus, CollabModalField, CollabModalTab, PeerRole, TAB_SPACES, Workspace,
};

use crate::icons::VectorIcon;
use crate::theme::Theme;
use crate::ui_layout::{
    HStack, VStack, draw_action_button, draw_modal_scrim_and_card, draw_text_input, draw_toggle_row,
};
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
    let frame = draw_modal_scrim_and_card(
        overlay,
        shaper,
        theme,
        ui_style,
        ui_bold,
        vw,
        vh,
        620.0,
        520.0,
        VectorIcon::Layers,
        "实时协作  (CRDT + E2EE 端到端加密)",
        hud.mouse_x,
        hud.mouse_y,
        hit_regions,
    );

    let mut stack = VStack::new(frame.pad_x, frame.body_y, frame.content_w, 8.0);
    let active_collab = ws.active_doc().and_then(|d| d.collab.as_ref());

    if let Some(session) = active_collab {
        render_active_session(
            session,
            &mut stack,
            frame.max_body_y,
            theme,
            shaper,
            ui_style,
            ui_bold,
            hud,
            overlay,
            hit_regions,
        );
    } else {
        render_pre_session(
            ws,
            tab,
            focused_field,
            join_url,
            passcode_input,
            relay_url_input,
            display_name_input,
            &mut stack,
            frame.max_body_y,
            theme,
            shaper,
            ui_style,
            ui_bold,
            hud,
            overlay,
            hit_regions,
        );
    }

    // Footer feedback / security isolation note
    overlay.bg_quads.push(QuadInstance::solid(
        frame.card.x + 14.0,
        frame.footer_y - 6.0,
        frame.card.w - 28.0,
        1.0,
        theme.border_hairline,
    ));
    let (msg, fg) = feedback.map_or(
        (
            "安全隔离：仅共享当前文档内存缓冲区，协作者无法访问你的本地目录、文件或终端。",
            theme.fg_muted,
        ),
        |fb| (fb, Rgba::from_hex(0xF87171, 1.0)),
    );
    shaper.shape_styled(
        msg,
        ui_style,
        frame.pad_x,
        frame.footer_y,
        24.0,
        frame.pad_x,
        frame.pad_x + frame.content_w,
        TAB_SPACES,
        fg,
        &mut overlay.fg_mono_glyphs,
        &mut overlay.color_glyphs,
    );
}

#[allow(clippy::too_many_arguments)]
fn render_active_session(
    session: &onetext_workspace::DocCollabSession,
    stack: &mut VStack,
    max_body_y: f32,
    theme: &Theme,
    shaper: &mut TextShaper,
    ui_style: TextStyle,
    ui_bold: TextStyle,
    hud: &TelemetryHud,
    overlay: &mut RenderLayer,
    hit_regions: &mut Vec<(Rect, UiAction)>,
) {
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

    let banner = stack.alloc_row(56.0);
    overlay.bg_quads.push(QuadInstance::rounded(
        banner.x,
        banner.y,
        banner.w,
        banner.h,
        8.0,
        Rgba::from_hex(status_hex, 0.12),
        1.0,
        Rgba::from_hex(status_hex, 0.40),
    ));
    overlay.fg_quads.push(QuadInstance::rounded(
        banner.x + 12.0,
        banner.y + 14.0,
        8.0,
        8.0,
        4.0,
        Rgba::from_hex(status_hex, 1.0),
        0.0,
        Rgba::TRANSPARENT,
    ));
    shaper.shape_styled(
        &format!("{}  ·  {}", session.room_title, status_txt),
        ui_bold,
        banner.x + 28.0,
        banner.y + 6.0,
        22.0,
        banner.x + 26.0,
        banner.x + banner.w - 12.0,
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
    shaper.shape_styled(
        &format!(
            "身份: {}  ·  {e2ee_txt}  ·  模式: {mode_txt}  ·  在线: {} 人",
            session.role.display_label(),
            session.online_count()
        ),
        ui_style,
        banner.x + 28.0,
        banner.y + 30.0,
        20.0,
        banner.x + 26.0,
        banner.x + banner.w - 12.0,
        TAB_SPACES,
        theme.fg_secondary,
        &mut overlay.fg_mono_glyphs,
        &mut overlay.color_glyphs,
    );

    stack.spacer(4.0);
    let btn_row = stack.alloc_row(28.0);
    let mut h = HStack::new(btn_row.x, btn_row.y, btn_row.h, 8.0);
    let (mx, my) = (hud.mouse_x, hud.mouse_y);
    if session.is_owner() {
        h.button(overlay, shaper, theme, ui_bold, "复制编辑链接", true, false, mx, my, UiAction::CopyCollabLink { editable: true }, hit_regions);
        h.button(overlay, shaper, theme, ui_style, "复制只读链接", false, false, mx, my, UiAction::CopyCollabLink { editable: false }, hit_regions);
        h.button(overlay, shaper, theme, ui_style, "重置链接", false, false, mx, my, UiAction::RotateCollabTokens, hit_regions);
        h.button(overlay, shaper, theme, ui_style, "关闭房间", false, true, mx, my, UiAction::LeaveOrCloseCollab, hit_regions);
    } else {
        h.button(overlay, shaper, theme, ui_style, "退出协作 (保留副本)", false, true, mx, my, UiAction::LeaveOrCloseCollab, hit_regions);
    }
    stack.spacer(4.0);

    // Pending knocks (Owner only)
    if session.is_owner() && !session.pending_knocks.is_empty() {
        stack.section_header(
            overlay,
            shaper,
            ui_bold,
            &format!("待审批加入申请 ({})", session.pending_knocks.len()),
            Rgba::from_hex(0xFBBF24, 1.0),
        );
        for req in session.pending_knocks.iter().take(3) {
            let row = stack.alloc_row(34.0);
            overlay.bg_quads.push(QuadInstance::rounded(
                row.x, row.y, row.w, row.h, 6.0,
                Rgba::from_hex(0x2B2212, 0.85), 1.0, Rgba::from_hex(0xFBBF24, 0.4),
            ));
            shaper.shape_styled(
                &format!("{}  请求加入", req.display_name),
                ui_style,
                row.x + 12.0, row.y, row.h,
                row.x + 10.0, row.x + row.w - 220.0,
                TAB_SPACES, theme.fg_primary,
                &mut overlay.fg_mono_glyphs, &mut overlay.color_glyphs,
            );
            let mut rx = row.x + row.w - 8.0;
            rx = draw_pill_button(overlay, shaper, theme, ui_style, rx, row.y + 5.0, 24.0, "拒绝", false, mx, my, UiAction::DecideCollabKnock { peer_id: req.peer_id, grant: None }, hit_regions) - 6.0;
            rx = draw_pill_button(overlay, shaper, theme, ui_style, rx, row.y + 5.0, 24.0, "允许只读", false, mx, my, UiAction::DecideCollabKnock { peer_id: req.peer_id, grant: Some(PeerRole::Viewer) }, hit_regions) - 6.0;
            let _ = draw_pill_button(overlay, shaper, theme, ui_bold, rx, row.y + 5.0, 24.0, "允许编辑", true, mx, my, UiAction::DecideCollabKnock { peer_id: req.peer_id, grant: Some(PeerRole::Editor) }, hit_regions);
        }
        stack.spacer(4.0);
    }

    stack.section_header(overlay, shaper, ui_bold, "在线协作者", theme.fg_secondary);
    let self_row = stack.alloc_row(30.0);
    draw_peer_row_bg(overlay, theme, self_row, theme.accent);
    shaper.shape_styled(
        &format!("{} (我)  ·  {}", session.display_name, session.role.display_label()),
        ui_style,
        self_row.x + 28.0, self_row.y, self_row.h,
        self_row.x + 26.0, self_row.x + self_row.w - 12.0,
        TAB_SPACES, theme.fg_primary,
        &mut overlay.fg_mono_glyphs, &mut overlay.color_glyphs,
    );

    let mut peers_sorted: Vec<_> = session.remote_peers.values().collect();
    peers_sorted.sort_by_key(|p| p.peer_id);
    for peer in peers_sorted {
        if stack.y + 32.0 > max_body_y {
            break;
        }
        let row = stack.alloc_row(32.0);
        draw_peer_row_bg(overlay, theme, row, Rgba::from_hex(peer.color_hex, 1.0));
        shaper.shape_styled(
            &format!("{}  ·  {}", peer.display_name, peer.role.display_label()),
            ui_style,
            row.x + 28.0, row.y, row.h,
            row.x + 26.0, row.x + row.w - 200.0,
            TAB_SPACES, theme.fg_primary,
            &mut overlay.fg_mono_glyphs, &mut overlay.color_glyphs,
        );
        let mut rx = row.x + row.w - 8.0;
        if session.is_owner() {
            rx = draw_pill_button(overlay, shaper, theme, ui_style, rx, row.y + 4.0, 24.0, "移出", false, mx, my, UiAction::KickCollabPeer(peer.peer_id), hit_regions) - 6.0;
            let next_role = if peer.role == PeerRole::Editor { PeerRole::Viewer } else { PeerRole::Editor };
            let role_btn = if next_role == PeerRole::Viewer { "设为只读" } else { "设为编辑" };
            rx = draw_pill_button(overlay, shaper, theme, ui_style, rx, row.y + 4.0, 24.0, role_btn, false, mx, my, UiAction::SetPeerRole { peer_id: peer.peer_id, role: next_role }, hit_regions) - 6.0;
        }
        let following = session.follow_peer_id == Some(peer.peer_id);
        let _ = draw_pill_button(overlay, shaper, theme, ui_style, rx, row.y + 4.0, 24.0, if following { "取消跟随" } else { "跟随视角" }, following, mx, my, UiAction::ToggleFollowPeer(peer.peer_id), hit_regions);
    }
}

#[allow(clippy::too_many_arguments)]
fn render_pre_session(
    ws: &Workspace,
    tab: CollabModalTab,
    focused_field: CollabModalField,
    join_url: &str,
    passcode_input: &str,
    relay_url_input: &str,
    display_name_input: &str,
    stack: &mut VStack,
    max_body_y: f32,
    theme: &Theme,
    shaper: &mut TextShaper,
    ui_style: TextStyle,
    ui_bold: TextStyle,
    hud: &TelemetryHud,
    overlay: &mut RenderLayer,
    hit_regions: &mut Vec<(Rect, UiAction)>,
) {
    let (mx, my) = (hud.mouse_x, hud.mouse_y);
    let tab_row = stack.alloc_row(28.0);
    let mut tabs = HStack::new(tab_row.x, tab_row.y, tab_row.h, 8.0);
    tabs.button(overlay, shaper, theme, if tab == CollabModalTab::Share { ui_bold } else { ui_style }, "发起共享", tab == CollabModalTab::Share, false, mx, my, UiAction::SwitchCollabTab(CollabModalTab::Share), hit_regions);
    tabs.button(overlay, shaper, theme, if tab == CollabModalTab::Join { ui_bold } else { ui_style }, "加入房间 / 局域网", tab == CollabModalTab::Join, false, mx, my, UiAction::SwitchCollabTab(CollabModalTab::Join), hit_regions);
    stack.spacer(4.0);

    let (x0, x1, half_w) = stack.split_two(14.0);
    let shared_row = stack.alloc_row(54.0);
    draw_text_input(overlay, shaper, theme, ui_style, x0, shared_row.y, half_w, "你的昵称", display_name_input, "例如 Alice", focused_field == CollabModalField::DisplayName, hud.cursor_visible, UiAction::FocusCollabField(CollabModalField::DisplayName), hit_regions);
    draw_text_input(overlay, shaper, theme, ui_style, x1, shared_row.y, half_w, "房间口令 (可选，6位数字)", passcode_input, "留空则无需口令", focused_field == CollabModalField::Passcode, hud.cursor_visible, UiAction::FocusCollabField(CollabModalField::Passcode), hit_regions);
    stack.spacer(2.0);

    match tab {
        CollabModalTab::Share => {
            let relay_row = stack.alloc_row(56.0);
            draw_text_input(overlay, shaper, theme, ui_style, relay_row.x, relay_row.y, relay_row.w, "自定义中继服务器地址 (可选，留空 = 一键本机局域网/直连)", relay_url_input, "例如 ws://collab.example.com:18765", focused_field == CollabModalField::RelayUrl, hud.cursor_visible, UiAction::FocusCollabField(CollabModalField::RelayUrl), hit_regions);
            stack.spacer(4.0);

            let t1 = stack.alloc_row(42.0);
            draw_toggle_row(overlay, shaper, theme, ui_style, t1, "局域网自动发现", "允许同 Wi-Fi / 内网用户看到此房间标题（绝不广播密钥与正文）", ws.collab.config.lan_discoverable, mx, my, UiAction::ToggleCollabLanDiscoverable, hit_regions);
            let t2 = stack.alloc_row(42.0);
            draw_toggle_row(overlay, shaper, theme, ui_style, t2, "需房主审批 (敲门机制)", "对方连入后须经你手动同意（可选给编辑/只读）才可查看文档", ws.collab.config.require_approval, mx, my, UiAction::ToggleCollabRequireApproval, hit_regions);
            let t3 = stack.alloc_row(42.0);
            draw_toggle_row(overlay, shaper, theme, ui_style, t3, "端到端加密 (ChaCha20-Poly1305 E2EE)", "密钥仅保存在分享链接 #k= 片段中，中继服务器无法读取正文", ws.collab.config.e2ee_enabled, mx, my, UiAction::ToggleCollabE2ee, hit_regions);

            stack.spacer(8.0);
            let actions_row = stack.alloc_row(32.0);
            let mut h = HStack::new(actions_row.x, actions_row.y, actions_row.h, 10.0);
            h.button(overlay, shaper, theme, ui_bold, "一键本机共享当前文档", true, false, mx, my, UiAction::StartLocalCollabHost, hit_regions);
            h.button(overlay, shaper, theme, ui_style, "通过中继服务器共享", false, false, mx, my, UiAction::StartRelayCollabHost, hit_regions);
        }
        CollabModalTab::Join => {
            let join_row = stack.alloc_row(56.0);
            draw_text_input(overlay, shaper, theme, ui_style, join_row.x, join_row.y, join_row.w - 110.0, "协作分享链接 (支持 Ctrl+V 粘贴)", join_url, "onetext://host:port/r/<room>?t=<token>#k=<key>", focused_field == CollabModalField::JoinUrl, hud.cursor_visible, UiAction::FocusCollabField(CollabModalField::JoinUrl), hit_regions);
            let _ = draw_action_button(overlay, shaper, theme, ui_bold, join_row.x + join_row.w - 100.0, join_row.y + 20.0, 32.0, "加入房间", true, false, mx, my, UiAction::JoinCollabByUrl, hit_regions);

            stack.spacer(4.0);
            stack.section_header(overlay, shaper, ui_bold, &format!("附近局域网房间 ({})", ws.collab.discovered_rooms.len()), theme.fg_secondary);

            if ws.collab.discovered_rooms.is_empty() {
                let empty = stack.alloc_row(68.0);
                overlay.bg_quads.push(QuadInstance::rounded(empty.x, empty.y, empty.w, empty.h, 8.0, Rgba::from_hex(0x131926, 0.72), 1.0, theme.border_hairline));
                shaper.shape_styled("正在自动扫描局域网共享文档 (UDP 18766)...", ui_style, empty.x + 16.0, empty.y + 14.0, 20.0, empty.x + 12.0, empty.x + empty.w - 12.0, TAB_SPACES, theme.fg_muted, &mut overlay.fg_mono_glyphs, &mut overlay.color_glyphs);
                shaper.shape_styled("若办公网屏蔽广播，可直接在上方粘贴 onetext:// 分享链接直连。", ui_style, empty.x + 16.0, empty.y + 36.0, 20.0, empty.x + 12.0, empty.x + empty.w - 12.0, TAB_SPACES, theme.fg_muted, &mut overlay.fg_mono_glyphs, &mut overlay.color_glyphs);
            } else {
                for room in &ws.collab.discovered_rooms {
                    if stack.y + 44.0 > max_body_y {
                        break;
                    }
                    let r = stack.alloc_row(44.0);
                    overlay.bg_quads.push(QuadInstance::rounded(r.x, r.y, r.w, r.h, 7.0, Rgba::from_hex(0x151D2C, 0.90), 1.0, theme.border_hairline));
                    let lock_tag = match (room.requires_passcode, room.requires_approval) {
                        (true, true) => " · 口令+审批",
                        (true, false) => " · 需口令",
                        (false, true) => " · 需审批",
                        (false, false) => "",
                    };
                    shaper.shape_styled(&format!("{}{lock_tag}", room.title), ui_bold, r.x + 12.0, r.y + 5.0, 18.0, r.x + 10.0, r.x + r.w - 104.0, TAB_SPACES, theme.fg_primary, &mut overlay.fg_mono_glyphs, &mut overlay.color_glyphs);
                    shaper.shape_styled(&format!("房主: {}  ·  {}", room.host_name, room.addr), ui_style, r.x + 12.0, r.y + 23.0, 16.0, r.x + 10.0, r.x + r.w - 104.0, TAB_SPACES, theme.fg_muted, &mut overlay.fg_mono_glyphs, &mut overlay.color_glyphs);
                    let _ = draw_pill_button(overlay, shaper, theme, ui_bold, r.x + r.w - 10.0, r.y + 10.0, 24.0, "申请加入", true, mx, my, UiAction::JoinCollabLanRoom { addr: room.addr.clone(), room_id: room.room_id.clone(), title: room.title.clone() }, hit_regions);
                }
            }
        }
    }
}

fn draw_peer_row_bg(overlay: &mut RenderLayer, theme: &Theme, row: Rect, dot_color: Rgba) {
    overlay.bg_quads.push(QuadInstance::rounded(
        row.x, row.y, row.w, row.h, 6.0,
        Rgba::from_hex(0x131926, 0.85), 1.0, theme.border_hairline,
    ));
    overlay.fg_quads.push(QuadInstance::rounded(
        row.x + 12.0,
        row.y + (row.h - 8.0) * 0.5,
        8.0,
        8.0,
        4.0,
        dot_color,
        0.0,
        Rgba::TRANSPARENT,
    ));
}
