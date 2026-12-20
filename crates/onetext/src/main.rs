#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod chrome;
mod collab_modal;
mod docks;
mod icons;
mod markdown_render;
mod menus;
mod mermaid_render;
mod modals;
mod platform_os;
mod scene;
mod sidebar;
mod telemetry;
mod theme;
mod ui_types;
mod viewer;

use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use onetext_display_map::compute_line_wrap_ranges;
use onetext_gpu::{
    FontSet, GpuRenderer, PrewarmedGpu, SceneBatch, TextShaper, TextStyle, default_cache_dir, wgpu,
};
use onetext_markdown::{
    MdBlockKind, TableAlign, compute_table_column_widths, inline_pill_extra_px, parse_inline_runs,
    quote_content_start_in_line, wrap_inline_runs,
};
use onetext_rope::Point;
use onetext_workspace::{
    SearchInputField, TAB_SPACES, Workspace, WorkspaceModal, default_config_dir,
    resolve_maven_invocation,
};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalPosition};
use winit::event::{ElementState, Ime, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{CursorIcon, Window, WindowAttributes, WindowId};

use crate::markdown_render::{measure_inline_run_px, style_for_inline};
use crate::platform_os::{
    AppUserEvent, install_crash_diagnostic_hook, install_cross_platform_desktop_launcher,
    load_embedded_window_icon, spawn_native_folder_picker, spawn_native_save_file_picker,
};
use crate::scene::WorkspaceSceneBuilder;
use crate::telemetry::{current_memory_stats, current_rss_mb, run_headless_gpu_benchmark};
use crate::ui_types::{
    AppMenuCategory, AppOverlayMenu, ContextTarget, FrameUiOutput, PaneLayout, TelemetryHud,
    UiAction,
};

const BASE_FONT_SIZE_PT: f32 = 15.0;
const CURSOR_BLINK_INTERVAL: Duration = Duration::from_millis(530);
const CURSOR_BLINK_IDLE_STOP: Duration = Duration::from_secs(5);
const RSS_SAMPLE_INTERVAL: Duration = Duration::from_secs(2);
const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(360);

struct CliOptions {
    target_path: Option<PathBuf>,
    collab_url: Option<String>,
    bench_startup: bool,
    bench_gpu: bool,
    install_desktop: bool,
}

impl CliOptions {
    fn parse() -> Self {
        let mut target_path = None;
        let mut collab_url = None;
        let mut bench_startup = false;
        let mut bench_gpu = false;
        let mut install_desktop = false;

        for arg in std::env::args().skip(1) {
            match arg.as_str() {
                "--bench-startup" => bench_startup = true,
                "--bench-gpu" => bench_gpu = true,
                "--install-desktop" => install_desktop = true,
                "--help" | "-h" => {
                    println!(
                        "OneText (onetext) v0.2 — Rust + wgpu Code & Feishu-Grade Markdown Editor\n\
                         Usage: onetext [OPTIONS] [FILE_OR_PROJECT_FOLDER | onetext://ROOM_LINK]\n\n\
                         Options:\n  \
                           --install-desktop Install OneText app icon & desktop launcher (Linux / SpinelOS / macOS / Windows)\n  \
                           --bench-startup   Open native window, present First Frame, report TTFF & memory, and exit\n  \
                           --bench-gpu       Run 1920x1080 120Hz scrolling, typing, Ctrl+X & mode-switch GPU benchmark"
                    );
                    std::process::exit(0);
                }
                _ if (arg.starts_with("onetext://") || arg.starts_with("ws://") || arg.starts_with("wss://"))
                    && collab_url.is_none() =>
                {
                    collab_url = Some(arg);
                }
                _ if !arg.starts_with('-') && target_path.is_none() => {
                    target_path = Some(PathBuf::from(arg));
                }
                _ => {}
            }
        }

        Self {
            target_path,
            collab_url,
            bench_startup,
            bench_gpu,
            install_desktop,
        }
    }
}

struct ParallelBootPayload {
    gpu_prewarm_task: Option<JoinHandle<Option<PrewarmedGpu>>>,
    content_task: Option<JoinHandle<Result<(TextShaper, Workspace), String>>>,
}

struct BlockDragSession {
    pane_idx: usize,
    block_idx: usize,
    drop_target_row: u32,
}

struct ScrollbarDragSession {
    pane_idx: usize,
    horizontal: bool,
    grab_offset_px: f32,
}

struct OneTextApp {
    boot_start: Instant,
    bench_startup: bool,
    cache_dir: PathBuf,
    event_proxy: EventLoopProxy<AppUserEvent>,
    initial_collab_url: Option<String>,
    boot_payload: ParallelBootPayload,

    // `renderer` MUST precede `window` so `wgpu::Surface` drops before the native Wayland/X11 window!
    renderer: Option<GpuRenderer>,
    window: Option<Arc<Window>>,
    shaper: Option<TextShaper>,
    workspace: Option<Workspace>,
    scene_builder: WorkspaceSceneBuilder,
    scene_batch: SceneBatch,
    last_ui: FrameUiOutput,

    logical_font_pt: f32,
    scale_factor: f64,
    modifiers: ModifiersState,
    cursor_pos_px: PhysicalPosition<f64>,
    mouse_selecting_pane: Option<usize>,
    block_drag: Option<BlockDragSession>,
    scrollbar_drag: Option<ScrollbarDragSession>,
    overlay_menu: AppOverlayMenu,
    pending_quit: bool,
    last_click: Option<(Instant, PhysicalPosition<f64>)>,
    focused: bool,

    last_input_time: Instant,
    next_blink_deadline: Instant,
    cursor_visible: bool,

    last_ime_rect: (i32, i32, i32),
    last_rss_sample: Instant,
    ttff_ms: Option<f64>,
    last_frame_us: u64,
    rss_mb: f64,
}

impl OneTextApp {
    fn new(
        boot_start: Instant,
        opts: &CliOptions,
        event_proxy: EventLoopProxy<AppUserEvent>,
    ) -> Self {
        let cache_dir = default_cache_dir();
        let config_dir = default_config_dir();

        // Thread A: Pre-initialize wgpu Instance + Adapter + Device at T=0ms
        let gpu_prewarm_task = Some(std::thread::spawn(GpuRenderer::prewarm_device));

        // Thread B: mmap cached font index + pre-warm ASCII + bootstrap Multi-Project Workspace in parallel
        let cache_for_b = cache_dir.clone();
        let path_for_b = opts.target_path.clone();
        let restore_config = if opts.bench_startup {
            None
        } else {
            Some(config_dir)
        };
        let content_task = Some(std::thread::spawn(move || {
            let fonts = FontSet::load_cached(&cache_for_b)?;
            let mut shaper = TextShaper::new(fonts, BASE_FONT_SIZE_PT.round());
            shaper.warm_ascii();
            let ws = Workspace::bootstrap(path_for_b.as_deref(), restore_config.as_deref());
            Ok((shaper, ws))
        }));

        let now = Instant::now();
        Self {
            boot_start,
            bench_startup: opts.bench_startup,
            cache_dir,
            event_proxy,
            initial_collab_url: opts.collab_url.clone(),
            boot_payload: ParallelBootPayload {
                gpu_prewarm_task,
                content_task,
            },
            window: None,
            renderer: None,
            shaper: None,
            workspace: None,
            scene_builder: WorkspaceSceneBuilder::new(),
            scene_batch: SceneBatch::with_capacity(12_288),
            last_ui: FrameUiOutput::default(),
            logical_font_pt: BASE_FONT_SIZE_PT,
            scale_factor: 1.0,
            modifiers: ModifiersState::empty(),
            cursor_pos_px: PhysicalPosition::new(0.0, 0.0),
            mouse_selecting_pane: None,
            block_drag: None,
            scrollbar_drag: None,
            overlay_menu: AppOverlayMenu::None,
            pending_quit: false,
            last_click: None,
            focused: true,
            last_input_time: now,
            next_blink_deadline: now + CURSOR_BLINK_INTERVAL,
            cursor_visible: true,
            last_ime_rect: (-1, -1, -1),
            last_rss_sample: now,
            ttff_ms: None,
            last_frame_us: 0,
            rss_mb: 0.0,
        }
    }

    fn note_user_activity(&mut self) {
        let now = Instant::now();
        self.last_input_time = now;
        self.cursor_visible = true;
        self.next_blink_deadline = now + CURSOR_BLINK_INTERVAL;
        if now.duration_since(self.last_rss_sample) >= RSS_SAMPLE_INTERVAL {
            self.rss_mb = current_rss_mb();
            self.last_rss_sample = now;
        }
        if let Some(ref win) = self.window {
            win.request_redraw();
        }
    }

    fn update_window_title(&self) {
        if let (Some(win), Some(ws)) = (self.window.as_ref(), self.workspace.as_ref()) {
            let ws_name = ws.file_tree.workspace_display_name();
            let doc_title = ws
                .active_doc()
                .map_or("OneText", |d| d.title.as_str());
            win.set_title(&format!("{doc_title} — {ws_name} — OneText"));
        }
    }

    fn render_now(&mut self, event_loop: &ActiveEventLoop) {
        let (Some(renderer), Some(shaper), Some(ws), Some(window)) = (
            self.renderer.as_mut(),
            self.shaper.as_mut(),
            self.workspace.as_mut(),
            self.window.as_ref(),
        ) else {
            return;
        };

        // Non-blocking checks for external file tree, background terminal, async search, or CRDT collab updates
        let _ = ws.file_tree.poll_fs_changes();
        let _ = ws.terminal.poll_output();
        let _ = ws.project_search.poll_results();
        let (_, follow_row) = ws.poll_collab();
        if let Some(target_row) = follow_row
            && let Some(pane) = ws.panes.get_mut(ws.active_pane)
        {
            let target_y = pane.display_map.row_metrics(target_row).top_y_px;
            pane.scroll_y_px = target_y.max(0.0);
        }
        // Broadcast local cursor/selection/scroll presence (~30Hz throttled) when collaborating
        let top_row = ws
            .panes
            .get(ws.active_pane)
            .map(|p| p.display_map.row_at_pixel_y(p.scroll_y_px).0)
            .unwrap_or(0);
        if let Some(doc) = ws.active_doc_mut() {
            doc.broadcast_local_presence(top_row);
        }

        let frame_t0 = Instant::now();
        let (vw, vh) = renderer.viewport_size();
        if self.rss_mb == 0.0 {
            self.rss_mb = current_rss_mb();
        }

        let hud = TelemetryHud {
            ttff_ms: self
                .ttff_ms
                .unwrap_or_else(|| self.boot_start.elapsed().as_secs_f64() * 1000.0),
            last_frame_us: self.last_frame_us,
            rss_mb: self.rss_mb,
            cursor_visible: self.cursor_visible && self.focused,
            mouse_x: self.cursor_pos_px.x as f32,
            mouse_y: self.cursor_pos_px.y as f32,
            dragging_block: self
                .block_drag
                .as_ref()
                .map(|d| (d.block_idx, d.drop_target_row)),
            overlay_menu: self.overlay_menu.clone(),
            software_renderer: renderer.init_info().is_software,
        };

        let ui_out =
            self.scene_builder
                .build(ws, renderer, shaper, vw, vh, hud, &mut self.scene_batch);

        match renderer.render_frame(shaper, &self.scene_batch, false) {
            Ok(()) => {}
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                let sz = window.inner_size();
                renderer.resize(sz.width, sz.height);
                renderer.reconfigure_surface();
                let _ = renderer.render_frame(shaper, &self.scene_batch, false);
            }
            Err(wgpu::SurfaceError::OutOfMemory) => {
                event_loop.exit();
                return;
            }
            Err(wgpu::SurfaceError::Timeout | wgpu::SurfaceError::Other) => {}
        }

        self.last_frame_us = frame_t0.elapsed().as_micros() as u64;

        // Only update Wayland/X11 IME cursor rectangle when it actually moved (eliminates per-frame IPC spam!)
        let (cx, cy, clh) = ui_out.active_cursor_screen;
        let ime_key = (cx.round() as i32, cy.round() as i32, clh.round() as i32);
        if ime_key != self.last_ime_rect && cx > 0.0 && cy >= 0.0 {
            self.last_ime_rect = ime_key;
            let cell_w = shaper.metrics().cell_width_px;
            window.set_ime_cursor_area(
                LogicalPosition::new(
                    cx as f64 / self.scale_factor,
                    cy as f64 / self.scale_factor,
                ),
                LogicalSize::new(
                    (cell_w as f64 / self.scale_factor).max(2.0),
                    (clh as f64 / self.scale_factor).max(14.0),
                ),
            );
        }

        self.last_ui = ui_out;

        if self.ttff_ms.is_none() {
            let ttff = self.boot_start.elapsed().as_secs_f64() * 1000.0;
            self.ttff_ms = Some(ttff);
            self.rss_mb = current_rss_mb();
            renderer.persist_pipeline_cache_once();

            if self.bench_startup {
                let info = renderer.init_info();
                let mem = current_memory_stats();
                println!("=== OneText M1+M2 Native Window Cold-Start Report ===");
                println!(
                    "Adapter              : {} ({:?}, {:?}, software={})",
                    info.adapter_name, info.backend, info.device_type, info.is_software
                );
                println!("PipelineCache Hit    : {}", info.pipeline_cache_disk_hit);
                println!("Cold-Start TTFF      : {:.2} ms", ttff);
                println!("First Frame Render   : {} µs", self.last_frame_us);
                println!(
                    "Memory (Private Heap): {:.2} MiB (RssAnon) | Shared Libs/Mmap: {:.2} MiB | Total VmRSS: {:.2} MiB",
                    mem.rss_anon_mb, mem.rss_file_mb, mem.vm_rss_mb
                );
                if let Some(doc) = ws.active_doc() {
                    println!(
                        "Document             : {} ({} bytes, {} lines)",
                        doc.title,
                        doc.buffer.len(),
                        doc.buffer.line_count()
                    );
                }
                event_loop.exit();
            }
        }
    }

    fn ensure_active_cursor_visible(&mut self) {
        let (Some(ws), Some(shaper)) = (self.workspace.as_mut(), self.shaper.as_mut()) else {
            return;
        };
        let p_idx = ws.active_pane.min(ws.panes.len().saturating_sub(1));
        let Some(pane_layout) = self.last_ui.panes.iter().find(|p| p.pane_idx == p_idx).copied()
        else {
            return;
        };

        let doc_id = ws.panes[p_idx].doc_id;
        let Some((pt, line_str)) = ws.doc(doc_id).map(|d| {
            let pt = d.primary_head_point();
            let mut line = String::new();
            d.buffer.write_line(pt.row, &mut line);
            (pt, line)
        }) else {
            return;
        };
        let line_vis_col =
            TextShaper::visual_column_at_byte(&line_str, pt.column as usize, TAB_SPACES) as f32;

        let pane = &mut ws.panes[p_idx];
        let rm = pane.display_map.row_metrics(pt.row);
        let unit_h = rm.unit_line_height_px.max(1.0) as f64;
        let (top, bottom) = if rm.wrapped_lines > 1 && rm.wrap_max_cols > 0 {
            let mut segs = Vec::with_capacity(8);
            compute_line_wrap_ranges(
                &line_str,
                0,
                rm.wrap_max_cols as usize,
                TAB_SPACES,
                &mut segs,
            );
            let col_b = pt.column as usize;
            let mut sub_idx = 0usize;
            for (si, sr) in segs.iter().enumerate() {
                if col_b < sr.end || si + 1 == segs.len() {
                    sub_idx = si;
                    break;
                }
            }
            let t = rm.top_y_px + (sub_idx as f64) * unit_h;
            (t, t + unit_h)
        } else {
            (rm.top_y_px, rm.top_y_px + (rm.height_px as f64))
        };
        let margin_y = (shaper.metrics().line_height_px as f64) * 1.5;
        let view_h = pane_layout.rect.h as f64;

        if pt.row == 0 && top == 0.0 {
            pane.scroll_y_px = 0.0;
        } else if top < pane.scroll_y_px + margin_y {
            pane.scroll_y_px = (top - margin_y).max(0.0);
        } else if bottom + margin_y > pane.scroll_y_px + view_h {
            pane.scroll_y_px = (bottom + margin_y - view_h).max(0.0);
        }

        if pane_layout.live_markdown {
            let max_sx = (pane_layout.content_max_w - pane_layout.visible_content_w).max(0.0);
            pane.scroll_x_px = pane.scroll_x_px.clamp(0.0, max_sx);
        } else if ws.soft_wrap {
            pane.scroll_x_px = 0.0;
        } else {
            let cx = line_vis_col * shaper.metrics().cell_width_px;
            let text_w = (pane_layout.rect.w - pane_layout.gutter_w - pane_layout.text_pad_left)
                .max(60.0);
            let margin_x = shaper.metrics().cell_width_px * 4.0;
            if cx < pane.scroll_x_px + margin_x {
                pane.scroll_x_px = (cx - margin_x).max(0.0);
            } else if cx + margin_x > pane.scroll_x_px + text_w {
                pane.scroll_x_px = (cx + margin_x - text_w).max(0.0);
            }
        }

        // Keep SplitSync sibling pane vertically synchronized!
        if ws.panes.len() == 2
            && ws.panes[0].doc_id == ws.panes[1].doc_id
            && ws.doc(doc_id).is_some_and(|d| d.is_markdown())
        {
            let other = 1 - p_idx;
            let other_top = ws.panes[other].display_map.row_metrics(pt.row).top_y_px;
            let rel_in_view = (ws.panes[p_idx].display_map.row_metrics(pt.row).top_y_px
                - ws.panes[p_idx].scroll_y_px)
                .max(0.0);
            ws.panes[other].scroll_y_px = (other_top - rel_in_view).max(0.0);
        }
    }

    fn trigger_native_folder_dialog(&mut self) {
        let start_dir = self
            .workspace
            .as_ref()
            .and_then(|ws| ws.file_tree.root().map(std::path::Path::to_path_buf))
            .or_else(|| std::env::current_dir().ok());
        let proxy = self.event_proxy.clone();
        if let Some(ref mut ws) = self.workspace {
            ws.modal = WorkspaceModal::None;
            ws.status_notice = Some("正在打开系统目录选择窗口...".into());
        }
        spawn_native_folder_picker(proxy, start_dir);
        self.note_user_activity();
    }

    /// Saves the active document in-place if it already has a path on disk (`force_save_as == false`),
    /// or launches the OS Save-File dialog (with seamless in-app `WorkspaceModal::SaveAs` fallback)
    /// preserving 100% of the untitled document's buffer content!
    fn trigger_save_doc(&mut self, force_save_as: bool) {
        let Some(ref mut ws) = self.workspace else {
            return;
        };
        let doc_id = ws.active_doc_id();
        let Some((editable, has_path)) = ws
            .doc(doc_id)
            .map(|d| (d.is_text_editable(), d.file_path.is_some()))
        else {
            return;
        };
        if !editable {
            return;
        }

        if !force_save_as && has_path {
            if let Some(doc) = ws.doc_mut(doc_id) {
                match doc.save_to_disk() {
                    Ok(_) => {
                        let title = doc.title.clone();
                        ws.status_notice = Some(format!("已保存: {title}"));
                        ws.persist_now();
                    }
                    Err(e) => {
                        ws.status_notice = Some(format!("保存失败: {e}"));
                    }
                }
            }
            self.note_user_activity();
            return;
        }

        let (base_dir, suggested_name) = ws.default_save_target_for_doc(doc_id);
        ws.modal = WorkspaceModal::None;
        ws.status_notice = Some("正在打开系统保存文件窗口...".into());
        spawn_native_save_file_picker(
            self.event_proxy.clone(),
            doc_id,
            base_dir,
            suggested_name,
        );
        self.note_user_activity();
    }

    fn dispatch_ui_action(&mut self, action: UiAction) {
        // Handle menu hover / toggle actions first without closing the cascading menu
        match action {
            UiAction::ToggleAppMenu => {
                self.overlay_menu = match self.overlay_menu {
                    AppOverlayMenu::AppMenu { .. } => AppOverlayMenu::None,
                    _ => AppOverlayMenu::AppMenu {
                        active_category: AppMenuCategory::File,
                    },
                };
                self.note_user_activity();
                return;
            }
            UiAction::HoverAppMenuCategory(cat) => {
                self.overlay_menu = AppOverlayMenu::AppMenu {
                    active_category: cat,
                };
                self.note_user_activity();
                return;
            }
            UiAction::OpenContextMenu(x, y, target) => {
                if let Some(ref mut ws) = self.workspace {
                    match &target {
                        ContextTarget::File(p) | ContextTarget::Folder { path: p, .. } => {
                            ws.file_tree.selected_path = Some(p.clone());
                        }
                        _ => {}
                    }
                }
                self.overlay_menu = AppOverlayMenu::ContextMenu { x, y, target };
                self.note_user_activity();
                return;
            }
            UiAction::DismissOverlayMenu => {
                self.overlay_menu = AppOverlayMenu::None;
                self.note_user_activity();
                return;
            }
            _ => {}
        }

        // Any executed command automatically dismisses any open overlay menu!
        self.overlay_menu = AppOverlayMenu::None;

        let Some(ref mut ws) = self.workspace else {
            return;
        };
        ws.status_notice = None;

        match action {
            UiAction::ToggleAppMenu
            | UiAction::HoverAppMenuCategory(_)
            | UiAction::OpenContextMenu(..)
            | UiAction::DismissOverlayMenu => {}
            UiAction::ToggleSidebar => {
                ws.sidebar_visible = !ws.sidebar_visible;
                ws.persist_now();
            }
            UiAction::SelectLeftActivity(panel_id) => {
                ws.left_panel_scroll_y_px = 0.0;
                ws.select_left_activity(&panel_id);
                if ws.sidebar_visible && ws.docks.active_left_panel == "onetext.search" {
                    ws.terminal.input_focused = false;
                    ws.project_search.active_field = SearchInputField::Query;
                } else {
                    ws.project_search.active_field = SearchInputField::None;
                }
            }
            UiAction::ToggleBottomDock => {
                ws.toggle_bottom_dock();
            }
            UiAction::SelectBottomPanel(panel_id) => {
                ws.select_bottom_panel(&panel_id);
            }
            UiAction::ToggleRightDock => {
                ws.toggle_right_dock();
            }
            UiAction::SelectRightPanel(panel_id) => {
                ws.select_right_panel(&panel_id);
            }
            UiAction::ReloadPlugins => {
                ws.reload_plugins();
            }
            UiAction::OpenPluginDetail(plugin_id) => {
                ws.open_plugin_detail_tab(&plugin_id);
                self.update_window_title();
            }
            UiAction::InstallPlugin(plugin_id) => {
                ws.install_marketplace_plugin(&plugin_id);
            }
            UiAction::UninstallPlugin(plugin_id) => {
                ws.uninstall_marketplace_plugin(&plugin_id);
            }
            UiAction::OpenPluginPanel(plugin_id) => {
                ws.activate_plugin_panel(&plugin_id);
            }
            UiAction::OpenNativeTerminal(dir_opt) => {
                ws.launch_native_terminal(dir_opt);
            }
            UiAction::FocusTerminalInput => {
                ws.project_search.active_field = SearchInputField::None;
                ws.terminal.input_focused = true;
            }
            UiAction::SubmitTerminalCommand => {
                let cmd = std::mem::take(&mut ws.terminal.input_line);
                if !cmd.trim().is_empty() {
                    ws.run_terminal_command(&cmd, None);
                }
            }
            UiAction::StopTerminalCommand => {
                ws.terminal.stop_running_command();
            }
            UiAction::ClearTerminalOutput => {
                ws.terminal.clear_output();
            }
            UiAction::RunMavenGoal { dir, goal } => {
                let cmd = resolve_maven_invocation(&dir, &goal);
                ws.run_terminal_command(&cmd, Some(dir));
            }
            UiAction::FocusTab(id) => {
                ws.focus_doc(id);
                self.update_window_title();
            }
            UiAction::CloseTab(id) => {
                ws.close_tab(id);
                self.update_window_title();
            }
            UiAction::NewUntitledTab => {
                ws.create_untitled_tab();
                self.update_window_title();
            }
            UiAction::CycleMarkdownMode => {
                ws.cycle_markdown_view_mode();
            }
            UiAction::ToggleMdSyntaxReveal => {
                if let Some(doc) = ws.active_doc_mut() {
                    doc.md_reveal_active_line_syntax = !doc.md_reveal_active_line_syntax;
                }
            }
            UiAction::ToggleSoftWrap => {
                ws.toggle_soft_wrap();
            }
            UiAction::ToggleSplitPane => {
                ws.toggle_split_pane();
            }
            UiAction::OpenFuzzyFinder => {
                ws.modal = WorkspaceModal::FuzzyFinder {
                    query: String::new(),
                    selected: 0,
                };
            }
            UiAction::OpenInFileSearch => {
                ws.modal = WorkspaceModal::InFileSearch {
                    query: String::new(),
                };
            }
            UiAction::OpenWorkspaceSearch => {
                ws.modal = WorkspaceModal::None;
                ws.open_workspace_search();
            }
            UiAction::FocusWorkspaceSearchField(field) => {
                ws.terminal.input_focused = false;
                ws.project_search.active_field = field;
            }
            UiAction::ToggleWorkspaceSearchCase => {
                ws.project_search.case_sensitive = !ws.project_search.case_sensitive;
                ws.trigger_workspace_search();
            }
            UiAction::ReplaceAllInWorkspace => {
                ws.replace_all_across_workspace();
            }
            UiAction::JumpToWorkspaceSearchHit {
                path,
                row,
                byte_range,
            } => {
                ws.project_search.active_field = SearchInputField::None;
                ws.jump_to_search_hit(path, row, byte_range);
                self.update_window_title();
                self.ensure_active_cursor_visible();
            }
            UiAction::OpenOutlinePanel => {
                ws.left_panel_scroll_y_px = 0.0;
                ws.project_search.active_field = SearchInputField::None;
                ws.sidebar_visible = true;
                ws.docks.active_left_panel = "onetext.outline".into();
                ws.persist_now();
            }
            UiAction::JumpToOutlineOffset { row, byte_offset } => {
                let _ = row;
                ws.project_search.active_field = SearchInputField::None;
                if let Some(doc) = ws.active_doc_mut()
                    && doc.is_text_editable()
                {
                    let clamped = byte_offset.min(doc.buffer.len());
                    doc.set_single_cursor(clamped);
                }
                self.ensure_active_cursor_visible();
            }
            UiAction::OpenProjectManager => {
                ws.prompt_project_manager();
            }
            UiAction::PickFolderNative => {
                self.trigger_native_folder_dialog();
                return;
            }
            UiAction::PromptOpenFolder => ws.prompt_open_folder(),
            UiAction::BrowseIntoFolder(dir) => ws.browse_open_folder_into(dir),
            UiAction::ConfirmOpenFolder(dir) | UiAction::AddProject(dir) => {
                ws.modal = WorkspaceModal::None;
                let _ = ws.add_project_dir(dir);
                self.update_window_title();
            }
            UiAction::RemoveProject(dir) => {
                ws.remove_project_dir(&dir);
                self.update_window_title();
            }
            UiAction::FocusProject(dir) => {
                ws.modal = WorkspaceModal::None;
                ws.sidebar_visible = true;
                ws.docks.active_left_panel = "onetext.explorer".into();
                ws.file_tree.reveal_path(&dir);
                ws.persist_now();
                self.update_window_title();
            }
            UiAction::ForgetRecentProject(dir) => {
                ws.forget_recent_project(&dir);
            }
            UiAction::PromptNewFile => ws.prompt_new_file(),
            UiAction::PromptNewFolder => ws.prompt_new_folder(),
            UiAction::PromptRenameSelected => ws.prompt_rename_selected(),
            UiAction::PromptDeleteSelected => ws.prompt_delete_selected(),
            UiAction::NewFileIn(dir) => ws.prompt_new_file_in(dir),
            UiAction::NewFolderIn(dir) => ws.prompt_new_folder_in(dir),
            UiAction::RenamePath(path) => ws.prompt_rename_path(path),
            UiAction::DeletePath(path) => ws.prompt_delete_path(path),
            UiAction::OpenInSplit(path) => {
                if let Err(e) = ws.open_file_in_split(path) {
                    ws.status_notice = Some(e);
                }
                self.update_window_title();
            }
            UiAction::CopyText(text) => {
                ws.clipboard.set_text(text, false);
                ws.status_notice = Some("已复制到剪贴板".into());
            }
            UiAction::ToggleTreeDir(path) => {
                ws.file_tree.toggle_dir(&path);
                ws.persist_now();
            }
            UiAction::OpenTreeFile(path) => {
                if let Err(e) = ws.open_or_focus_file(path) {
                    ws.status_notice = Some(e);
                }
                self.update_window_title();
            }
            UiAction::EditorUndo => {
                if let Some(doc) = ws.active_doc_mut()
                    && doc.is_text_editable()
                {
                    doc.undo();
                }
                self.ensure_active_cursor_visible();
            }
            UiAction::EditorRedo => {
                if let Some(doc) = ws.active_doc_mut()
                    && doc.is_text_editable()
                {
                    doc.redo();
                }
                self.ensure_active_cursor_visible();
            }
            UiAction::EditorCut => {
                let id = ws.active_doc_id();
                let mut cb = std::mem::take(&mut ws.clipboard);
                if let Some(doc) = ws.doc_mut(id)
                    && doc.is_text_editable()
                {
                    doc.cut_to_clipboard(&mut cb);
                }
                ws.clipboard = cb;
                ws.refresh_slash_menu_trigger();
                self.ensure_active_cursor_visible();
            }
            UiAction::EditorCopy => {
                let id = ws.active_doc_id();
                let mut cb = std::mem::take(&mut ws.clipboard);
                if let Some(doc) = ws.doc(id)
                    && doc.is_text_editable()
                {
                    doc.copy_to_clipboard(&mut cb);
                }
                ws.clipboard = cb;
            }
            UiAction::EditorPaste => {
                let id = ws.active_doc_id();
                let mut cb = std::mem::take(&mut ws.clipboard);
                if let Some(doc) = ws.doc_mut(id)
                    && doc.is_text_editable()
                {
                    doc.paste_from_clipboard(&mut cb);
                }
                ws.clipboard = cb;
                ws.refresh_slash_menu_trigger();
                self.ensure_active_cursor_visible();
            }
            UiAction::EditorSelectAll => {
                if let Some(doc) = ws.active_doc_mut()
                    && doc.is_text_editable()
                {
                    doc.select_all();
                }
            }
            UiAction::EditorSave => {
                self.trigger_save_doc(false);
                return;
            }
            UiAction::EditorSaveAs => {
                self.trigger_save_doc(true);
                return;
            }
            UiAction::ZoomDelta(dir) => {
                let img_zoomed = ws.active_doc_mut().is_some_and(|d| {
                    d.adjust_image_zoom(if dir > 0 { 1.25 } else { 0.80 })
                });
                if !img_zoomed {
                    self.logical_font_pt = (self.logical_font_pt + dir as f32).clamp(9.0, 42.0);
                    if let Some(ref mut shaper) = self.shaper {
                        shaper
                            .set_font_size((self.logical_font_pt * self.scale_factor as f32).round());
                    }
                }
            }
            UiAction::ZoomReset => {
                let img_reset = ws.active_doc_mut().is_some_and(|d| d.set_image_zoom(None));
                if !img_reset {
                    self.logical_font_pt = BASE_FONT_SIZE_PT;
                    if let Some(ref mut shaper) = self.shaper {
                        shaper
                            .set_font_size((self.logical_font_pt * self.scale_factor as f32).round());
                    }
                }
            }
            UiAction::QuitApp => {
                ws.persist_now();
                self.pending_quit = true;
            }
            UiAction::ImageZoomStep(factor) => {
                if let Some(doc) = ws.active_doc_mut() {
                    doc.adjust_image_zoom(factor);
                }
            }
            UiAction::ImageZoomFit => {
                if let Some(doc) = ws.active_doc_mut() {
                    doc.set_image_zoom(None);
                }
            }
            UiAction::ImageZoomOneToOne => {
                if let Some(doc) = ws.active_doc_mut() {
                    doc.set_image_zoom(Some(1.0));
                }
            }
            UiAction::ToggleCheckbox { pane_idx, row } => {
                ws.active_pane = pane_idx.min(ws.panes.len().saturating_sub(1));
                if let Some(doc) = ws.active_doc_mut() {
                    doc.toggle_markdown_checkbox(row);
                }
            }
            UiAction::InsertBlockBelow {
                pane_idx,
                after_row,
            } => {
                ws.active_pane = pane_idx.min(ws.panes.len().saturating_sub(1));
                if let Some(doc) = ws.active_doc_mut() {
                    let line_end = doc.buffer.line_range(after_row).end;
                    doc.set_single_cursor(line_end);
                    doc.insert_text("\n/");
                }
                ws.refresh_slash_menu_trigger();
            }
            UiAction::StartBlockDrag {
                pane_idx,
                block_idx,
            } => {
                ws.active_pane = pane_idx.min(ws.panes.len().saturating_sub(1));
                let start_row = ws
                    .active_doc()
                    .and_then(|d| d.markdown.as_ref())
                    .and_then(|m| m.blocks().get(block_idx))
                    .map_or(0, |b| b.row_range.start);
                self.block_drag = Some(BlockDragSession {
                    pane_idx,
                    block_idx,
                    drop_target_row: start_row,
                });
            }
            UiAction::TableAddRow(pane_idx) => {
                ws.active_pane = pane_idx.min(ws.panes.len().saturating_sub(1));
                if let Some(doc) = ws.active_doc_mut() {
                    doc.table_insert_row_below();
                }
            }
            UiAction::TableAddCol(pane_idx) => {
                ws.active_pane = pane_idx.min(ws.panes.len().saturating_sub(1));
                if let Some(doc) = ws.active_doc_mut() {
                    doc.table_insert_col_right();
                }
            }
            UiAction::TableFormat(pane_idx) => {
                ws.active_pane = pane_idx.min(ws.panes.len().saturating_sub(1));
                if let Some(doc) = ws.active_doc_mut() {
                    doc.format_table_at_cursor();
                }
            }
            UiAction::ToggleMermaidSource {
                pane_idx,
                start_row,
            } => {
                ws.active_pane = pane_idx.min(ws.panes.len().saturating_sub(1));
                if let Some(doc) = ws.active_doc_mut() {
                    doc.toggle_mermaid_source(start_row);
                }
            }
            UiAction::FormatInline(delim) => {
                if let Some(doc) = ws.active_doc_mut() {
                    doc.toggle_markdown_inline_delimiter(delim);
                }
            }
            UiAction::FormatLink => {
                if let Some(doc) = ws.active_doc_mut() {
                    doc.wrap_markdown_link();
                }
            }
            UiAction::ExecuteSlashCommand(idx) => {
                let candidates = ws.current_slash_candidates();
                if let (Some(slash), Some(&cmd)) = (ws.slash_menu.take(), candidates.get(idx))
                    && let Some(doc) = ws.active_doc_mut()
                {
                    doc.execute_slash_command(slash.slash_byte_offset, cmd);
                }
            }
            UiAction::PickFuzzyFile(path) => {
                ws.modal = WorkspaceModal::None;
                let _ = ws.open_or_focus_file(path);
                self.update_window_title();
            }
            UiAction::SearchStep(forward) => {
                if let WorkspaceModal::InFileSearch { ref query } = ws.modal.clone() {
                    ws.find_next_in_active_doc(query, forward);
                }
                self.ensure_active_cursor_visible();
            }
            UiAction::SubmitModal => {
                ws.submit_active_modal();
                self.update_window_title();
            }
            UiAction::CloseModal => {
                ws.close_collab_modal_if_open();
                ws.modal = WorkspaceModal::None;
            }
            UiAction::ConsumeModalClick => {}

            // M3 Real-Time Collaboration Actions
            UiAction::OpenCollabModal => {
                let tab = onetext_workspace::CollabModalTab::Share;
                ws.open_collab_modal(tab);
            }
            UiAction::SwitchCollabTab(new_tab) => {
                if let WorkspaceModal::Collab {
                    ref mut tab,
                    ref mut focused_field,
                    ref mut feedback,
                    ..
                } = ws.modal
                {
                    *tab = new_tab;
                    *feedback = None;
                    *focused_field = match new_tab {
                        onetext_workspace::CollabModalTab::Share => {
                            onetext_workspace::CollabModalField::DisplayName
                        }
                        onetext_workspace::CollabModalTab::Join => {
                            onetext_workspace::CollabModalField::JoinUrl
                        }
                    };
                }
            }
            UiAction::FocusCollabField(field) => {
                if let WorkspaceModal::Collab {
                    ref mut focused_field,
                    ..
                } = ws.modal
                {
                    *focused_field = field;
                }
            }
            UiAction::ToggleCollabLanDiscoverable => {
                ws.collab.config.lan_discoverable = !ws.collab.config.lan_discoverable;
                ws.collab.save_config();
            }
            UiAction::ToggleCollabRequireApproval => {
                ws.collab.config.require_approval = !ws.collab.config.require_approval;
                ws.collab.save_config();
            }
            UiAction::ToggleCollabE2ee => {
                ws.collab.config.e2ee_enabled = !ws.collab.config.e2ee_enabled;
                ws.collab.save_config();
            }
            UiAction::StartLocalCollabHost => {
                if let WorkspaceModal::Collab {
                    ref display_name_input,
                    ref passcode_input,
                    ref relay_url_input,
                    ..
                } = ws.modal
                {
                    ws.collab.config.display_name = if display_name_input.trim().is_empty() {
                        "OneText 用户".into()
                    } else {
                        display_name_input.trim().to_string()
                    };
                    ws.collab.config.passcode = passcode_input.trim().to_string();
                    ws.collab.config.default_relay_url = relay_url_input.trim().to_string();
                    ws.collab.save_config();
                }
                match ws.start_local_collab_host() {
                    Ok(_) => {
                        if let WorkspaceModal::Collab { ref mut feedback, .. } = ws.modal {
                            *feedback = None;
                        }
                    }
                    Err(e) => {
                        if let WorkspaceModal::Collab { ref mut feedback, .. } = ws.modal {
                            *feedback = Some(e);
                        }
                    }
                }
            }
            UiAction::StartRelayCollabHost => {
                let relay_url = if let WorkspaceModal::Collab {
                    ref display_name_input,
                    ref passcode_input,
                    ref relay_url_input,
                    ..
                } = ws.modal
                {
                    ws.collab.config.display_name = if display_name_input.trim().is_empty() {
                        "OneText 用户".into()
                    } else {
                        display_name_input.trim().to_string()
                    };
                    ws.collab.config.passcode = passcode_input.trim().to_string();
                    relay_url_input.clone()
                } else {
                    ws.collab.config.default_relay_url.clone()
                };
                match ws.start_relay_collab_host(&relay_url) {
                    Ok(_) => {
                        if let WorkspaceModal::Collab { ref mut feedback, .. } = ws.modal {
                            *feedback = None;
                        }
                    }
                    Err(e) => {
                        if let WorkspaceModal::Collab { ref mut feedback, .. } = ws.modal {
                            *feedback = Some(e);
                        }
                    }
                }
            }
            UiAction::JoinCollabByUrl => {
                let (url, pass, name) = if let WorkspaceModal::Collab {
                    ref join_url,
                    ref passcode_input,
                    ref display_name_input,
                    ..
                } = ws.modal
                {
                    (
                        join_url.clone(),
                        (!passcode_input.trim().is_empty())
                            .then(|| passcode_input.trim().to_string()),
                        display_name_input.trim().to_string(),
                    )
                } else {
                    (String::new(), None, String::new())
                };
                if !name.is_empty() {
                    ws.collab.config.display_name = name;
                    ws.collab.save_config();
                }
                match ws.join_collab_url(&url, pass, None) {
                    Ok(_) => {
                        ws.close_collab_modal_if_open();
                        self.update_window_title();
                    }
                    Err(e) => {
                        if let WorkspaceModal::Collab { ref mut feedback, .. } = ws.modal {
                            *feedback = Some(e);
                        }
                    }
                }
            }
            UiAction::JoinCollabLanRoom {
                addr,
                room_id,
                title,
            } => {
                let pass = if let WorkspaceModal::Collab {
                    ref passcode_input,
                    ref display_name_input,
                    ..
                } = ws.modal
                {
                    if !display_name_input.trim().is_empty() {
                        ws.collab.config.display_name = display_name_input.trim().to_string();
                        ws.collab.save_config();
                    }
                    (!passcode_input.trim().is_empty()).then(|| passcode_input.trim().to_string())
                } else {
                    None
                };
                let url = format!("onetext://{addr}/r/{room_id}?t=lan-knock");
                match ws.join_collab_url(&url, pass, Some(title)) {
                    Ok(_) => {
                        ws.close_collab_modal_if_open();
                        self.update_window_title();
                    }
                    Err(e) => {
                        if let WorkspaceModal::Collab { ref mut feedback, .. } = ws.modal {
                            *feedback = Some(e);
                        }
                    }
                }
            }
            UiAction::CopyCollabLink { editable } => {
                let link_opt = ws
                    .active_doc()
                    .and_then(|d| d.collab.as_ref())
                    .and_then(|c| c.share_info.as_ref())
                    .map(|info| {
                        if editable {
                            info.edit_link()
                        } else {
                            info.view_link()
                        }
                    });
                if let Some(link) = link_opt {
                    ws.clipboard.set_text(link, false);
                    ws.status_notice = Some(if editable {
                        "已复制「可编辑」协作分享链接".into()
                    } else {
                        "已复制「只读」协作分享链接".into()
                    });
                }
            }
            UiAction::LeaveOrCloseCollab => {
                ws.leave_active_collab();
                ws.close_collab_modal_if_open();
            }
            UiAction::RotateCollabTokens => {
                if let Some(doc) = ws.active_doc()
                    && let Some(ref c) = doc.collab
                {
                    c.client.rotate_tokens();
                }
            }
            UiAction::DecideCollabKnock { peer_id, grant } => {
                if let Some(doc) = ws.active_doc_mut()
                    && let Some(ref mut c) = doc.collab
                {
                    c.decide_knock(peer_id, grant);
                }
            }
            UiAction::ToggleFollowPeer(peer_id) => {
                if let Some(doc) = ws.active_doc_mut()
                    && let Some(ref mut c) = doc.collab
                {
                    if c.follow_peer_id == Some(peer_id) {
                        c.follow_peer_id = None;
                        ws.status_notice = Some("已退出视角跟随".into());
                    } else {
                        c.follow_peer_id = Some(peer_id);
                        if let Some(p) = c.remote_peers.get(&peer_id) {
                            ws.status_notice = Some(format!("正在跟随视角：{}", p.display_name));
                        }
                    }
                }
            }
            UiAction::SetPeerRole { peer_id, role } => {
                if let Some(doc) = ws.active_doc()
                    && let Some(ref c) = doc.collab
                {
                    c.client.set_peer_role(peer_id, role);
                }
            }
            UiAction::KickCollabPeer(peer_id) => {
                if let Some(doc) = ws.active_doc()
                    && let Some(ref c) = doc.collab
                {
                    c.client.kick_peer(peer_id);
                }
            }
        }
        self.note_user_activity();
    }

    /// Maps a screen `(px, py)` inside `pane_layout` to an exact UTF-8 byte offset in that pane's document.
    fn screen_pos_to_doc_offset(&mut self, pane_layout: PaneLayout, px: f32, py: f32) -> Option<usize> {
        let (Some(ws), Some(shaper)) = (self.workspace.as_ref(), self.shaper.as_mut()) else {
            return None;
        };
        let pane = ws.panes.get(pane_layout.pane_idx)?;
        let doc = ws.doc(pane.doc_id)?;
        let snap = doc.snapshot();

        let rel_y = (py - pane_layout.rect.y).max(0.0) as f64 + pane.scroll_y_px;
        let (row, sub_y_off) = pane.display_map.row_at_pixel_y(rel_y);
        let rm = pane.display_map.row_metrics(row);
        let line_range = snap.line_range(row);
        let line = snap.slice_to_string(line_range.clone());

        let base_origin_x = if pane_layout.live_markdown && ws.soft_wrap {
            pane_layout.rect.x + pane_layout.gutter_w + pane_layout.text_pad_left
        } else {
            pane_layout.rect.x + pane_layout.gutter_w + pane_layout.text_pad_left - pane.scroll_x_px
        };

        if !pane_layout.live_markdown {
            let rel_x = (px - base_origin_x).max(0.0);
            let vis_col = rel_x / shaper.metrics().cell_width_px.max(1.0);
            if rm.wrapped_lines > 1 && rm.wrap_max_cols > 0 {
                let mut segs = Vec::with_capacity(8);
                compute_line_wrap_ranges(&line, 0, rm.wrap_max_cols as usize, TAB_SPACES, &mut segs);
                let sub_idx = ((sub_y_off / rm.unit_line_height_px.max(1.0)).floor() as usize)
                    .min(segs.len().saturating_sub(1));
                let seg_r = &segs[sub_idx];
                let seg_slice = &line[seg_r.clone()];
                let mut byte_in_seg =
                    TextShaper::byte_at_visual_column(seg_slice, vis_col, TAB_SPACES);
                if sub_idx + 1 < segs.len() && byte_in_seg >= seg_slice.len() && !seg_slice.is_empty() {
                    byte_in_seg = seg_slice
                        .char_indices()
                        .next_back()
                        .map_or(0, |(idx, _)| idx);
                }
                return Some(line_range.start + seg_r.start + byte_in_seg);
            }
            let byte_col = TextShaper::byte_at_visual_column(&line, vis_col, TAB_SPACES);
            return Some(snap.point_to_offset(Point::new(row, byte_col as u32)));
        }

        // Live Block Markdown proportional, syntax-hidden & soft-wrapped hit-testing
        let base_font_px = shaper.metrics().font_size_px;
        let cell_w = shaper.metrics().cell_width_px;
        let row_font_px = (base_font_px * rm.font_scale).round();
        let theme = crate::theme::Theme::dark();
        let clip_min = pane_layout.rect.x + pane_layout.gutter_w;
        let clip_max = pane_layout.rect.x + pane_layout.rect.w - 14.0;

        let mut content_start = 0usize;
        let mut pen_x = base_origin_x;
        let reveal_raw = doc.md_reveal_active_line_syntax && row == doc.primary_head_point().row;

        if let Some(ref md) = doc.markdown
            && let Some(block) = md.block_at_row(row)
        {
            match &block.kind {
                MdBlockKind::CodeFence { mermaid, .. } => {
                    if mermaid.is_some()
                        && !doc.md_expanded_mermaid_rows.contains(&block.row_range.start)
                    {
                        return Some(line_range.start);
                    }
                    let code_style = TextStyle::mono((base_font_px * 0.94).round());
                    let card_x = clip_min + 4.0;
                    let card_w = (pane_layout.rect.w - pane_layout.gutter_w - 22.0).max(40.0);
                    let fence_line_w = shaper.x_offset_for_styled_byte(&line, code_style, line.len(), TAB_SPACES);
                    let fence_overflow = (fence_line_w + 32.0 - card_w).max(0.0);
                    let eff_sx = if rm.wrapped_lines > 1 { 0.0 } else { pane.scroll_x_px.min(fence_overflow) };
                    let text_x = card_x + 14.0 - eff_sx;
                    if rm.wrapped_lines > 1 && rm.wrap_max_cols > 0 {
                        let mut segs = Vec::with_capacity(8);
                        compute_line_wrap_ranges(
                            &line,
                            0,
                            rm.wrap_max_cols as usize,
                            TAB_SPACES,
                            &mut segs,
                        );
                        let sub_idx = ((sub_y_off / rm.unit_line_height_px.max(1.0)).floor()
                            as usize)
                            .min(segs.len().saturating_sub(1));
                        let seg_r = &segs[sub_idx];
                        let local_b = shaper.byte_at_styled_x(
                            &line[seg_r.clone()],
                            code_style,
                            (px - text_x).max(0.0),
                            TAB_SPACES,
                        );
                        return Some(line_range.start + seg_r.start + local_b);
                    }
                    let local_b =
                        shaper.byte_at_styled_x(&line, code_style, (px - text_x).max(0.0), TAB_SPACES);
                    return Some(line_range.start + local_b);
                }
                MdBlockKind::Table(tbl) if !reveal_raw => {
                    if let Some((logical_r, (_, cells))) = tbl
                        .rows
                        .iter()
                        .enumerate()
                        .find(|(_, (br, _))| *br == row)
                    {
                        let is_header = logical_r == 0;
                        let table_avail_w = (clip_max - clip_min - 12.0).max(200.0);
                        let (col_widths, total_table_w) =
                            compute_table_column_widths(tbl, table_avail_w, |txt, st, hdr| {
                                measure_inline_run_px(shaper, txt, st, base_font_px, hdr)
                            });
                        let eff_sx = pane.scroll_x_px.min((total_table_w - table_avail_w).max(0.0));
                        let mut cell_x = clip_min + 6.0 - eff_sx;
                        for (ci, cell) in cells.iter().enumerate() {
                            let col_w = col_widths.get(ci).copied().unwrap_or(120.0);
                            if px >= cell_x && px <= cell_x + col_w || ci + 1 == cells.len() {
                                let runs = parse_inline_runs(&cell.text, 0, false);
                                let inner_w = (col_w - 24.0).max(32.0);
                                let wrapped = wrap_inline_runs(&cell.text, &runs, inner_w, 0.0, |txt, st| {
                                    measure_inline_run_px(shaper, txt, st, base_font_px, is_header)
                                });
                                let v_idx = (((sub_y_off - rm.pad_top_px).max(0.0)
                                    / rm.unit_line_height_px.max(1.0))
                                    .floor() as usize)
                                    .min(wrapped.len().saturating_sub(1));
                                let vline = &wrapped[v_idx];
                                let align = tbl.alignments.get(ci).copied().unwrap_or(TableAlign::Left);
                                let align_dx = match align {
                                    TableAlign::Left => 0.0,
                                    TableAlign::Center => ((inner_w - vline.width_px) * 0.5).max(0.0),
                                    TableAlign::Right => (inner_w - vline.width_px).max(0.0),
                                };
                                let rel_x = px - (cell_x + 12.0 + align_dx);
                                if rel_x <= 0.0 || vline.segments.is_empty() {
                                    let first_b = vline.segments.first().map_or(0, |s| s.line_byte_range.start);
                                    return Some(cell.content_byte_range.start + first_b.min(cell.text.len()));
                                }
                                for seg in &vline.segments {
                                    if rel_x <= seg.x_offset_px + seg.width_px {
                                        if seg.display_override.is_some() {
                                            return Some(cell.content_byte_range.start + seg.line_byte_range.end.min(cell.text.len()));
                                        }
                                        let (pl, _) = inline_pill_extra_px(&seg.style);
                                        let (ts, _) = style_for_inline(&seg.style, base_font_px, is_header, theme.fg_primary, &theme);
                                        let slice = &cell.text[seg.line_byte_range.clone()];
                                        let sub_b = shaper.byte_at_styled_x(
                                            slice, ts, (rel_x - seg.x_offset_px - pl).max(0.0), TAB_SPACES,
                                        );
                                        return Some(cell.content_byte_range.start + seg.line_byte_range.start + sub_b);
                                    }
                                }
                                let end_b = vline.segments.last().map_or(cell.text.len(), |s| s.line_byte_range.end);
                                return Some(cell.content_byte_range.start + end_b.min(cell.text.len()));
                            }
                            cell_x += col_w;
                        }
                    }
                    return Some(line_range.start);
                }
                MdBlockKind::Heading {
                    content_byte_offset,
                    ..
                } if !reveal_raw => {
                    content_start = content_byte_offset.saturating_sub(line_range.start);
                }
                MdBlockKind::TaskItem {
                    indent_cols,
                    content_byte_offset,
                    ..
                } if !reveal_raw => {
                    content_start = content_byte_offset.saturating_sub(line_range.start);
                    let box_sz = (base_font_px * 1.05).round().clamp(14.0, 22.0);
                    pen_x += (*indent_cols as f32) * cell_w + box_sz + 9.0;
                }
                MdBlockKind::BulletItem {
                    indent_cols,
                    content_byte_offset,
                } if !reveal_raw => {
                    content_start = content_byte_offset.saturating_sub(line_range.start);
                    pen_x += (*indent_cols as f32) * cell_w + 18.0;
                }
                MdBlockKind::OrderedItem {
                    indent_cols,
                    ordinal,
                    content_byte_offset,
                } if !reveal_raw => {
                    content_start = content_byte_offset.saturating_sub(line_range.start);
                    let marker = format!("{ordinal}. ");
                    let mw = shaper.x_offset_for_styled_byte(
                        &marker,
                        TextStyle::sans(row_font_px, true, false),
                        marker.len(),
                        TAB_SPACES,
                    );
                    pen_x += (*indent_cols as f32) * cell_w + mw + 2.0;
                }
                MdBlockKind::Callout { .. } | MdBlockKind::BlockQuote if !reveal_raw => {
                    pen_x += 14.0;
                    content_start = quote_content_start_in_line(&line);
                }
                _ => {}
            }
        }

        let runs = parse_inline_runs(&line, content_start, reveal_raw);
        let mut segs = Vec::with_capacity(8);
        if rm.wrapped_lines > 1 && rm.wrap_max_cols > 0 {
            compute_line_wrap_ranges(
                &line,
                content_start,
                rm.wrap_max_cols as usize,
                TAB_SPACES,
                &mut segs,
            );
        } else {
            let cs = content_start.min(line.len());
            segs.push(cs..line.len());
        }
        let sub_idx = ((sub_y_off / rm.unit_line_height_px.max(1.0)).floor() as usize)
            .min(segs.len().saturating_sub(1));
        let seg_r = &segs[sub_idx];

        if runs.is_empty() || px <= pen_x {
            return Some(line_range.start + seg_r.start.min(line.len()));
        }

        for run in &runs {
            let ov_s = run.line_byte_range.start.max(seg_r.start);
            let ov_e = run.line_byte_range.end.min(seg_r.end);
            if ov_s >= ov_e {
                continue;
            }
            let vis_slice = if let Some(ref ov) = run.display_override {
                if ov_s == run.line_byte_range.start {
                    ov.as_str()
                } else {
                    continue;
                }
            } else {
                &line[ov_s..ov_e]
            };
            let (st, _) = style_for_inline(&run.style, row_font_px, rm.bold, theme.fg_primary, &theme);
            let (pl, pr) = inline_pill_extra_px(&run.style);
            let w = shaper.x_offset_for_styled_byte(vis_slice, st, vis_slice.len(), TAB_SPACES);
            if px <= pen_x + pl + w + pr {
                if run.display_override.is_some() {
                    return Some(line_range.start + ov_e);
                }
                let sub_b = shaper.byte_at_styled_x(vis_slice, st, (px - pen_x - pl).max(0.0), TAB_SPACES);
                return Some(line_range.start + ov_s + sub_b);
            }
            pen_x += pl + w + pr;
        }

        if sub_idx + 1 < segs.len() && seg_r.end > seg_r.start {
            let last_ch_start = line[seg_r.clone()]
                .char_indices()
                .next_back()
                .map_or(seg_r.start, |(idx, _)| seg_r.start + idx);
            return Some(line_range.start + last_ch_start);
        }
        Some(line_range.start + seg_r.end.min(line.len()))
    }

    fn handle_modal_key_input(&mut self, event: &winit::event::KeyEvent) -> bool {
        let Some(ref mut ws) = self.workspace else {
            return false;
        };
        if matches!(ws.modal, WorkspaceModal::None) {
            return false;
        }

        let shift = self.modifiers.shift_key();
        match event.logical_key {
            Key::Named(NamedKey::Escape) => {
                ws.close_collab_modal_if_open();
                ws.modal = WorkspaceModal::None;
                self.note_user_activity();
                return true;
            }
            Key::Named(NamedKey::Tab) => {
                if let WorkspaceModal::Collab {
                    tab,
                    ref mut focused_field,
                    ..
                } = ws.modal
                {
                    use onetext_workspace::{CollabModalField as F, CollabModalTab as T};
                    *focused_field = match (tab, *focused_field) {
                        (T::Share, F::DisplayName) => F::Passcode,
                        (T::Share, F::Passcode) => F::RelayUrl,
                        (T::Share, _) => F::DisplayName,
                        (T::Join, F::DisplayName) => F::Passcode,
                        (T::Join, F::Passcode) => F::JoinUrl,
                        (T::Join, _) => F::DisplayName,
                    };
                    self.note_user_activity();
                    return true;
                }
            }
            Key::Named(NamedKey::Enter) => {
                if let WorkspaceModal::InFileSearch { ref query } = ws.modal.clone() {
                    ws.find_next_in_active_doc(query, !shift);
                    self.ensure_active_cursor_visible();
                } else {
                    ws.submit_active_modal();
                    self.update_window_title();
                }
                self.note_user_activity();
                return true;
            }
            Key::Named(NamedKey::ArrowUp) => {
                match &mut ws.modal {
                    WorkspaceModal::FuzzyFinder { selected, .. }
                    | WorkspaceModal::OpenFolder { selected, .. }
                    | WorkspaceModal::ProjectManager { selected } => {
                        *selected = selected.saturating_sub(1);
                        self.note_user_activity();
                        return true;
                    }
                    _ => {}
                }
            }
            Key::Named(NamedKey::ArrowDown) => {
                let pm_max = ws.project_manager_items().len().min(10).saturating_sub(1);
                match &mut ws.modal {
                    WorkspaceModal::FuzzyFinder { selected, .. } => {
                        *selected = (*selected + 1).min(9);
                        self.note_user_activity();
                        return true;
                    }
                    WorkspaceModal::OpenFolder {
                        subdirs, selected, ..
                    } => {
                        let max_i = subdirs.len().min(9).saturating_sub(1);
                        *selected = (*selected + 1).min(max_i);
                        self.note_user_activity();
                        return true;
                    }
                    WorkspaceModal::ProjectManager { selected } => {
                        *selected = (*selected + 1).min(pm_max);
                        self.note_user_activity();
                        return true;
                    }
                    _ => {}
                }
            }
            Key::Named(NamedKey::ArrowRight) => {
                if let WorkspaceModal::OpenFolder {
                    ref subdirs,
                    selected,
                    ..
                } = ws.modal
                    && let Some(sub) = subdirs.get(selected).cloned()
                {
                    ws.browse_open_folder_into(sub);
                    self.note_user_activity();
                    return true;
                }
            }
            Key::Named(NamedKey::Backspace) => {
                match &mut ws.modal {
                    WorkspaceModal::FuzzyFinder { query, selected } => {
                        query.pop();
                        *selected = 0;
                    }
                    WorkspaceModal::InFileSearch { query } => {
                        query.pop();
                    }
                    WorkspaceModal::NewFile { input, .. }
                    | WorkspaceModal::SaveAs { input, .. }
                    | WorkspaceModal::NewFolder { input, .. }
                    | WorkspaceModal::RenameEntry { input, .. } => {
                        input.pop();
                    }
                    WorkspaceModal::OpenFolder { current_dir, .. } => {
                        if let Some(parent) = current_dir.parent().map(std::path::Path::to_path_buf)
                        {
                            ws.browse_open_folder_into(parent);
                        }
                    }
                    WorkspaceModal::Collab {
                        focused_field,
                        join_url,
                        passcode_input,
                        relay_url_input,
                        display_name_input,
                        ..
                    } => {
                        use onetext_workspace::CollabModalField as F;
                        match focused_field {
                            F::JoinUrl => {
                                join_url.pop();
                            }
                            F::Passcode => {
                                passcode_input.pop();
                            }
                            F::RelayUrl => {
                                relay_url_input.pop();
                            }
                            F::DisplayName => {
                                display_name_input.pop();
                            }
                        }
                    }
                    _ => {}
                }
                self.note_user_activity();
                return true;
            }
            _ => {}
        }

        let primary_mod = self.modifiers.control_key() || self.modifiers.super_key();
        // Support `Ctrl+V` paste directly into Collaboration modal fields!
        if primary_mod
            && matches!(event.logical_key, Key::Character(ref s) if s.eq_ignore_ascii_case("v"))
            && matches!(ws.modal, WorkspaceModal::Collab { .. })
        {
            let (clip, _) = ws.clipboard.get_text();
            let clean = clip.replace(['\r', '\n'], "").trim().to_string();
            if !clean.is_empty()
                && let WorkspaceModal::Collab {
                    focused_field,
                    join_url,
                    passcode_input,
                    relay_url_input,
                    display_name_input,
                    ..
                } = &mut ws.modal
            {
                use onetext_workspace::CollabModalField as F;
                match focused_field {
                    F::JoinUrl => join_url.push_str(&clean),
                    F::Passcode => passcode_input.push_str(&clean),
                    F::RelayUrl => relay_url_input.push_str(&clean),
                    F::DisplayName => display_name_input.push_str(&clean),
                }
            }
            self.note_user_activity();
            return true;
        }
        if !primary_mod
            && !self.modifiers.alt_key()
            && let Some(ref txt) = event.text
        {
            let clean: String = txt.chars().filter(|&c| c >= ' ' && c != '\u{7f}').collect();
            if !clean.is_empty() {
                let mut live_search = None;
                match &mut ws.modal {
                    WorkspaceModal::FuzzyFinder { query, selected } => {
                        query.push_str(&clean);
                        *selected = 0;
                    }
                    WorkspaceModal::InFileSearch { query } => {
                        query.push_str(&clean);
                        live_search = Some(query.clone());
                    }
                    WorkspaceModal::NewFile { input, .. }
                    | WorkspaceModal::SaveAs { input, .. }
                    | WorkspaceModal::NewFolder { input, .. }
                    | WorkspaceModal::RenameEntry { input, .. } => {
                        input.push_str(&clean);
                    }
                    WorkspaceModal::Collab {
                        focused_field,
                        join_url,
                        passcode_input,
                        relay_url_input,
                        display_name_input,
                        ..
                    } => {
                        use onetext_workspace::CollabModalField as F;
                        match focused_field {
                            F::JoinUrl => join_url.push_str(&clean),
                            F::Passcode => passcode_input.push_str(&clean),
                            F::RelayUrl => relay_url_input.push_str(&clean),
                            F::DisplayName => display_name_input.push_str(&clean),
                        }
                    }
                    WorkspaceModal::OpenFolder { .. }
                    | WorkspaceModal::ProjectManager { .. }
                    | WorkspaceModal::ConfirmDelete { .. }
                    | WorkspaceModal::None => {}
                }
                if let Some(q) = live_search {
                    ws.find_next_in_active_doc(&q, true);
                    self.ensure_active_cursor_visible();
                }
                self.note_user_activity();
                return true;
            }
        }
        true
    }
}

impl ApplicationHandler<AppUserEvent> for OneTextApp {
    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: AppUserEvent) {
        match event {
            AppUserEvent::FolderPicked(dir) => {
                if let Some(ref mut ws) = self.workspace {
                    ws.modal = WorkspaceModal::None;
                    let _ = ws.add_project_dir(dir);
                }
                self.update_window_title();
                self.note_user_activity();
            }
            AppUserEvent::FallbackInAppFolderBrowser => {
                if let Some(ref mut ws) = self.workspace {
                    ws.prompt_open_folder();
                }
                self.note_user_activity();
            }
            AppUserEvent::SavePathPicked { doc_id, path } => {
                if let Some(ref mut ws) = self.workspace {
                    ws.modal = WorkspaceModal::None;
                    if let Err(e) = ws.save_doc_as(doc_id, path) {
                        ws.status_notice = Some(format!("保存失败: {e}"));
                    }
                }
                self.update_window_title();
                self.note_user_activity();
            }
            AppUserEvent::FallbackInAppSaveAs(doc_id) => {
                if let Some(ref mut ws) = self.workspace {
                    ws.status_notice = None;
                    ws.prompt_save_as(doc_id);
                }
                self.note_user_activity();
            }
            AppUserEvent::DialogCancelled => {
                if let Some(ref mut ws) = self.workspace {
                    ws.status_notice = None;
                }
                self.note_user_activity();
            }
            AppUserEvent::CollabWakeup => {
                let mut should_redraw = false;
                if let Some(ref mut ws) = self.workspace {
                    let (changed, follow_row) = ws.poll_collab();
                    should_redraw = changed;
                    if let Some(target_row) = follow_row
                        && let Some(pane) = ws.panes.get_mut(ws.active_pane)
                    {
                        pane.scroll_y_px = pane.display_map.row_metrics(target_row).top_y_px.max(0.0);
                        should_redraw = true;
                    }
                }
                if should_redraw && let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
        }
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let attrs = WindowAttributes::default()
            .with_title("OneText")
            .with_inner_size(LogicalSize::new(1360.0, 860.0))
            .with_window_icon(load_embedded_window_icon());

        #[cfg(target_os = "linux")]
        let attrs = {
            use winit::platform::wayland::WindowAttributesExtWayland;
            use winit::platform::x11::WindowAttributesExtX11;
            let a = WindowAttributesExtWayland::with_name(attrs, "dev.onetext.OneText", "onetext");
            WindowAttributesExtX11::with_name(a, "dev.onetext.OneText", "onetext")
        };

        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .expect("Failed to create native OS window"),
        );
        window.set_ime_allowed(true);
        self.scale_factor = window.scale_factor();

        let (mut shaper, workspace) = self
            .boot_payload
            .content_task
            .take()
            .expect("content_task")
            .join()
            .expect("content_task panicked")
            .expect("Failed to initialize fonts or workspace");

        let physical_font_px = (self.logical_font_pt * self.scale_factor as f32).round();
        if (physical_font_px - shaper.metrics().font_size_px).abs() > 0.1 {
            shaper.set_font_size(physical_font_px);
            shaper.warm_ascii();
        }

        let prewarmed = self
            .boot_payload
            .gpu_prewarm_task
            .take()
            .expect("gpu_prewarm_task")
            .join()
            .expect("gpu_prewarm_task panicked");

        let renderer = GpuRenderer::new_windowed(
            prewarmed,
            Arc::clone(&window),
            &self.cache_dir,
            !self.bench_startup,
        )
        .expect("Failed to initialize wgpu renderer");

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.shaper = Some(shaper);
        let mut ws = workspace;
        let wakeup_proxy = self.event_proxy.clone();
        ws.collab.set_wakeup(Arc::new(move || {
            let _ = wakeup_proxy.send_event(AppUserEvent::CollabWakeup);
        }));
        if let Some(url) = self.initial_collab_url.take() {
            let _ = ws.join_collab_url(&url, None, None);
        }
        self.workspace = Some(ws);
        self.update_window_title();

        self.render_now(event_loop);
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => {
                if let Some(ref ws) = self.workspace
                    && !self.bench_startup
                {
                    ws.persist_now();
                }
                event_loop.exit();
            }
            WindowEvent::Focused(focused) => {
                self.focused = focused;
                if focused {
                    self.note_user_activity();
                } else {
                    if let Some(ref ws) = self.workspace
                        && !self.bench_startup
                    {
                        ws.persist_now();
                    }
                    if let Some(ref win) = self.window {
                        win.request_redraw();
                    }
                }
            }
            WindowEvent::Resized(size) => {
                if let Some(ref mut renderer) = self.renderer {
                    renderer.resize(size.width, size.height);
                }
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.scale_factor = scale_factor;
                if let Some(ref mut shaper) = self.shaper {
                    shaper.set_font_size((self.logical_font_pt * scale_factor as f32).round());
                    shaper.warm_ascii();
                }
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(mods) => {
                self.modifiers = mods.state();
            }
            WindowEvent::Ime(ime) => {
                if let Some(ref mut ws) = self.workspace {
                    if !matches!(ws.modal, WorkspaceModal::None) {
                        if let Ime::Commit(text) = ime {
                            let mut live_search = None;
                            match &mut ws.modal {
                                WorkspaceModal::FuzzyFinder { query, selected } => {
                                    query.push_str(&text);
                                    *selected = 0;
                                }
                                WorkspaceModal::InFileSearch { query } => {
                                    query.push_str(&text);
                                    live_search = Some(query.clone());
                                }
                                WorkspaceModal::NewFile { input, .. }
                                | WorkspaceModal::SaveAs { input, .. }
                                | WorkspaceModal::NewFolder { input, .. }
                                | WorkspaceModal::RenameEntry { input, .. } => {
                                    input.push_str(&text);
                                }
                                _ => {}
                            }
                            if let Some(q) = live_search {
                                ws.find_next_in_active_doc(&q, true);
                            }
                            self.note_user_activity();
                        }
                        return;
                    }

                    if ws.project_search.is_input_focused()
                        && ws.sidebar_visible
                        && ws.docks.active_left_panel == "onetext.search"
                    {
                        if let Ime::Commit(text) = ime {
                            let is_q = ws.project_search.active_field == SearchInputField::Query;
                            if let Some(buf) = ws.project_search.active_input_mut() {
                                buf.push_str(&text);
                            }
                            if is_q {
                                ws.trigger_workspace_search();
                            }
                            self.note_user_activity();
                        }
                        return;
                    }

                    if ws.terminal.input_focused && ws.docks.bottom_visible {
                        if let Ime::Commit(text) = ime {
                            ws.terminal.input_line.push_str(&text);
                            self.note_user_activity();
                        }
                        return;
                    }

                    if let Some(doc) = ws.active_doc_mut()
                        && doc.is_text_editable()
                    {
                        match ime {
                            Ime::Enabled => {}
                            Ime::Preedit(text, _) => {
                                doc.ime_preedit = if text.is_empty() { None } else { Some(text) };
                                self.note_user_activity();
                            }
                            Ime::Commit(text) => {
                                doc.ime_preedit = None;
                                doc.insert_text(&text);
                                ws.refresh_slash_menu_trigger();
                                self.ensure_active_cursor_visible();
                                self.note_user_activity();
                            }
                            Ime::Disabled => {
                                doc.ime_preedit = None;
                                if let Some(ref win) = self.window {
                                    win.request_redraw();
                                }
                            }
                        }
                    }
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let primary_mod = self.modifiers.control_key() || self.modifiers.super_key();
                let shift = self.modifiers.shift_key();
                let alt = self.modifiers.alt_key();

                if self.overlay_menu.is_open() {
                    if event.logical_key == Key::Named(NamedKey::Escape) {
                        self.overlay_menu = AppOverlayMenu::None;
                        self.note_user_activity();
                        return;
                    }
                    self.overlay_menu = AppOverlayMenu::None;
                }

                // Global modal-opening shortcuts take priority even while another modal is open
                if primary_mod
                    && let Key::Character(ref ch) = event.logical_key
                {
                    match ch.as_str() {
                        "p" | "P" => {
                            if let Some(ref mut ws) = self.workspace {
                                ws.modal = WorkspaceModal::FuzzyFinder {
                                    query: String::new(),
                                    selected: 0,
                                };
                                self.note_user_activity();
                            }
                            return;
                        }
                        "f" | "F" => {
                            if let Some(ref mut ws) = self.workspace {
                                if shift {
                                    ws.modal = WorkspaceModal::None;
                                    ws.open_workspace_search();
                                } else {
                                    let seed = ws
                                        .active_doc()
                                        .and_then(|d| {
                                            let snap = d.snapshot();
                                            let r = d.primary().byte_range(&snap);
                                            if !r.is_empty() && r.len() <= 64 {
                                                let s = snap.slice_to_string(r);
                                                (!s.contains('\n')).then_some(s)
                                            } else {
                                                None
                                            }
                                        })
                                        .unwrap_or_default();
                                    ws.modal = WorkspaceModal::InFileSearch { query: seed };
                                }
                                self.note_user_activity();
                            }
                            return;
                        }
                        "q" | "Q" => {
                            if let Some(ref ws) = self.workspace
                                && !self.bench_startup
                            {
                                ws.persist_now();
                            }
                            event_loop.exit();
                            return;
                        }
                        _ => {}
                    }
                }

                // Route input to active modal if open
                if self.handle_modal_key_input(&event) {
                    return;
                }

                // Route input to Left `搜索` (`Ctrl+Shift+F`) full-text search/replace inputs when focused
                if !primary_mod
                    && !alt
                    && let Some(ref mut ws) = self.workspace
                    && ws.project_search.is_input_focused()
                    && ws.sidebar_visible
                    && ws.docks.active_left_panel == "onetext.search"
                {
                    match event.logical_key {
                        Key::Named(NamedKey::Escape) => {
                            ws.project_search.active_field = SearchInputField::None;
                            self.note_user_activity();
                            return;
                        }
                        Key::Named(NamedKey::Tab) => {
                            ws.project_search.active_field = match ws.project_search.active_field {
                                SearchInputField::Query => SearchInputField::Replace,
                                _ => SearchInputField::Query,
                            };
                            self.note_user_activity();
                            return;
                        }
                        Key::Named(NamedKey::Enter) => {
                            if ws.project_search.active_field == SearchInputField::Replace {
                                ws.replace_all_across_workspace();
                            } else if let Some(first) = ws.project_search.hits.first().cloned() {
                                ws.jump_to_search_hit(
                                    first.file_path,
                                    first.row,
                                    first.file_byte_range,
                                );
                                self.update_window_title();
                                self.ensure_active_cursor_visible();
                            } else {
                                ws.trigger_workspace_search();
                            }
                            self.note_user_activity();
                            return;
                        }
                        Key::Named(NamedKey::Backspace) => {
                            let is_q = ws.project_search.active_field == SearchInputField::Query;
                            if let Some(buf) = ws.project_search.active_input_mut() {
                                buf.pop();
                            }
                            if is_q {
                                ws.trigger_workspace_search();
                            }
                            self.note_user_activity();
                            return;
                        }
                        _ => {
                            if let Some(ref txt) = event.text {
                                let clean: String =
                                    txt.chars().filter(|&c| c >= ' ' && c != '\u{7f}').collect();
                                if !clean.is_empty() {
                                    let is_q =
                                        ws.project_search.active_field == SearchInputField::Query;
                                    if let Some(buf) = ws.project_search.active_input_mut() {
                                        buf.push_str(&clean);
                                    }
                                    if is_q {
                                        ws.trigger_workspace_search();
                                    }
                                    self.note_user_activity();
                                    return;
                                }
                            }
                        }
                    }
                }

                // Route input to Bottom `Terminal` command bar when focused (unless Ctrl/Alt shortcut)
                if !primary_mod
                    && !alt
                    && let Some(ref mut ws) = self.workspace
                    && ws.terminal.input_focused
                    && ws.docks.bottom_visible
                {
                    match event.logical_key {
                        Key::Named(NamedKey::Escape) => {
                            ws.terminal.input_focused = false;
                            self.note_user_activity();
                            return;
                        }
                        Key::Named(NamedKey::Enter) => {
                            let cmd = std::mem::take(&mut ws.terminal.input_line);
                            if !cmd.trim().is_empty() {
                                ws.run_terminal_command(&cmd, None);
                            }
                            self.note_user_activity();
                            return;
                        }
                        Key::Named(NamedKey::Backspace) => {
                            ws.terminal.input_line.pop();
                            self.note_user_activity();
                            return;
                        }
                        _ => {
                            if let Some(ref txt) = event.text {
                                let clean: String =
                                    txt.chars().filter(|&c| c >= ' ' && c != '\u{7f}').collect();
                                if !clean.is_empty() {
                                    ws.terminal.input_line.push_str(&clean);
                                    self.note_user_activity();
                                    return;
                                }
                            }
                        }
                    }
                }

                // Handle `/` Slash Command Menu navigation (`Up`, `Down`, `Enter`, `Tab`, `Esc`)
                if let Some(ref mut ws) = self.workspace
                    && ws.slash_menu.is_some()
                {
                    let candidates = ws.current_slash_candidates();
                    let max_n = candidates.len().min(8);
                    match event.logical_key {
                        Key::Named(NamedKey::Escape) => {
                            ws.slash_menu = None;
                            self.note_user_activity();
                            return;
                        }
                        Key::Named(NamedKey::ArrowUp) if max_n > 0 => {
                            if let Some(ref mut sm) = ws.slash_menu {
                                sm.selected = if sm.selected == 0 {
                                    max_n - 1
                                } else {
                                    sm.selected - 1
                                };
                            }
                            self.note_user_activity();
                            return;
                        }
                        Key::Named(NamedKey::ArrowDown) if max_n > 0 => {
                            if let Some(ref mut sm) = ws.slash_menu {
                                sm.selected = (sm.selected + 1) % max_n;
                            }
                            self.note_user_activity();
                            return;
                        }
                        Key::Named(NamedKey::Enter | NamedKey::Tab) if max_n > 0 => {
                            let sel = ws
                                .slash_menu
                                .take()
                                .map(|s| (s.slash_byte_offset, s.selected.min(max_n - 1)));
                            if let Some((off, idx)) = sel
                                && let Some(&cmd) = candidates.get(idx)
                                && let Some(doc) = ws.active_doc_mut()
                            {
                                doc.execute_slash_command(off, cmd);
                            }
                            self.ensure_active_cursor_visible();
                            self.note_user_activity();
                            return;
                        }
                        _ => {}
                    }
                }

                // `Alt + B` toggles sidebar, `Alt + Z` toggles Soft Wrap unambiguously anywhere
                if alt
                    && !primary_mod
                    && let Key::Character(ref ch) = event.logical_key
                {
                    match ch.as_str() {
                        "b" | "B" => {
                            if let Some(ref mut ws) = self.workspace {
                                ws.sidebar_visible = !ws.sidebar_visible;
                                self.note_user_activity();
                            }
                            return;
                        }
                        "z" | "Z" => {
                            if let Some(ref mut ws) = self.workspace {
                                ws.toggle_soft_wrap();
                                self.note_user_activity();
                            }
                            return;
                        }
                        _ => {}
                    }
                }

                // `F2` renames selected explorer item
                if event.logical_key == Key::Named(NamedKey::F2) {
                    if let Some(ref mut ws) = self.workspace {
                        ws.prompt_rename_selected();
                        self.note_user_activity();
                    }
                    return;
                }

                // Primary `Ctrl / Cmd` Shortcuts
                if primary_mod {
                    if event.logical_key == Key::Named(NamedKey::Tab) {
                        if let Some(ref mut ws) = self.workspace {
                            ws.cycle_tab(!shift);
                            self.update_window_title();
                            self.note_user_activity();
                        }
                        return;
                    }

                    if let Key::Character(ref ch) = event.logical_key {
                        let mut shortcut_handled = true;
                        match ch.as_str() {
                            "c" | "C" => {
                                if let Some(ref mut ws) = self.workspace {
                                    if ws.terminal.input_focused
                                        && ws.docks.bottom_visible
                                        && ws.terminal.running
                                    {
                                        ws.terminal.stop_running_command();
                                    } else {
                                        let id = ws.active_doc_id();
                                        let mut cb = std::mem::take(&mut ws.clipboard);
                                        if let Some(doc) = ws.doc(id) {
                                            doc.copy_to_clipboard(&mut cb);
                                        }
                                        ws.clipboard = cb;
                                    }
                                }
                            }
                            "x" | "X" => {
                                if shift {
                                    if let Some(ref mut ws) = self.workspace {
                                        ws.select_left_activity("onetext.extensions");
                                    }
                                } else {
                                    if let Some(ref mut ws) = self.workspace {
                                        let id = ws.active_doc_id();
                                        let mut cb = std::mem::take(&mut ws.clipboard);
                                        if let Some(doc) = ws.doc_mut(id) {
                                            doc.cut_to_clipboard(&mut cb);
                                        }
                                        ws.clipboard = cb;
                                        ws.refresh_slash_menu_trigger();
                                    }
                                    self.ensure_active_cursor_visible();
                                }
                            }
                            "v" | "V" => {
                                if let Some(ref mut ws) = self.workspace {
                                    if ws.project_search.is_input_focused()
                                        && ws.sidebar_visible
                                        && ws.docks.active_left_panel == "onetext.search"
                                    {
                                        let (txt, _) = ws.clipboard.get_text();
                                        let clean: String = txt
                                            .chars()
                                            .filter(|&c| c >= ' ' && c != '\u{7f}')
                                            .collect();
                                        let is_q =
                                            ws.project_search.active_field == SearchInputField::Query;
                                        if let Some(buf) = ws.project_search.active_input_mut() {
                                            buf.push_str(&clean);
                                        }
                                        if is_q {
                                            ws.trigger_workspace_search();
                                        }
                                    } else if ws.terminal.input_focused && ws.docks.bottom_visible {
                                        let (txt, _) = ws.clipboard.get_text();
                                        let clean: String = txt
                                            .chars()
                                            .filter(|&c| c >= ' ' && c != '\u{7f}')
                                            .collect();
                                        ws.terminal.input_line.push_str(&clean);
                                    } else {
                                        let id = ws.active_doc_id();
                                        let mut cb = std::mem::take(&mut ws.clipboard);
                                        if let Some(doc) = ws.doc_mut(id) {
                                            doc.paste_from_clipboard(&mut cb);
                                        }
                                        ws.clipboard = cb;
                                        ws.refresh_slash_menu_trigger();
                                        self.ensure_active_cursor_visible();
                                    }
                                }
                            }
                            "z" | "Z" => {
                                if let Some(ref mut ws) = self.workspace
                                    && let Some(doc) = ws.active_doc_mut()
                                {
                                    if shift {
                                        doc.redo();
                                    } else {
                                        doc.undo();
                                    }
                                }
                                self.ensure_active_cursor_visible();
                            }
                            "y" | "Y" => {
                                if let Some(ref mut ws) = self.workspace
                                    && let Some(doc) = ws.active_doc_mut()
                                {
                                    doc.redo();
                                }
                                self.ensure_active_cursor_visible();
                            }
                            "a" | "A" => {
                                if let Some(ref mut ws) = self.workspace
                                    && let Some(doc) = ws.active_doc_mut()
                                {
                                    doc.select_all();
                                }
                            }
                            "d" | "D" => {
                                if let Some(ref mut ws) = self.workspace
                                    && let Some(doc) = ws.active_doc_mut()
                                {
                                    doc.select_word_or_next_occurrence();
                                }
                                self.ensure_active_cursor_visible();
                            }
                            "l" | "L" if shift => {
                                if let Some(ref mut ws) = self.workspace
                                    && let Some(doc) = ws.active_doc_mut()
                                {
                                    doc.select_all_occurrences();
                                }
                            }
                            "/" => {
                                if let Some(ref mut ws) = self.workspace
                                    && let Some(doc) = ws.active_doc_mut()
                                {
                                    doc.toggle_line_comment();
                                }
                            }
                            "b" | "B" => {
                                if let Some(ref mut ws) = self.workspace {
                                    if alt {
                                        ws.toggle_right_dock();
                                    } else {
                                        let md_has_sel = ws.active_doc().is_some_and(|d| {
                                            d.is_markdown()
                                                && (shift || !d.primary().is_empty(&d.snapshot()))
                                        });
                                        if md_has_sel {
                                            if let Some(doc) = ws.active_doc_mut() {
                                                doc.toggle_markdown_inline_delimiter("**");
                                            }
                                        } else {
                                            ws.sidebar_visible = !ws.sidebar_visible;
                                            ws.persist_now();
                                        }
                                    }
                                }
                            }
                            "j" | "J" => {
                                if let Some(ref mut ws) = self.workspace {
                                    ws.toggle_bottom_dock();
                                }
                            }
                            "i" | "I" => {
                                if let Some(ref mut ws) = self.workspace
                                    && let Some(doc) = ws.active_doc_mut()
                                    && doc.is_markdown()
                                {
                                    doc.toggle_markdown_inline_delimiter("*");
                                }
                            }
                            "e" | "E" => {
                                if let Some(ref mut ws) = self.workspace {
                                    if shift {
                                        ws.select_left_activity("onetext.explorer");
                                    } else if let Some(doc) = ws.active_doc_mut()
                                        && doc.is_markdown()
                                    {
                                        doc.toggle_markdown_inline_delimiter("`");
                                    }
                                }
                            }
                            "k" | "K" => {
                                if let Some(ref mut ws) = self.workspace
                                    && let Some(doc) = ws.active_doc_mut()
                                    && doc.is_markdown()
                                {
                                    doc.wrap_markdown_link();
                                }
                            }
                            "m" | "M" if shift => {
                                if let Some(ref mut ws) = self.workspace {
                                    ws.cycle_markdown_view_mode();
                                }
                            }
                            "\\" => {
                                if let Some(ref mut ws) = self.workspace {
                                    ws.toggle_split_pane();
                                }
                            }
                            "n" | "N" => {
                                if let Some(ref mut ws) = self.workspace {
                                    if shift {
                                        ws.prompt_new_folder();
                                    } else if alt {
                                        ws.prompt_new_file();
                                    } else {
                                        ws.create_untitled_tab();
                                        self.update_window_title();
                                    }
                                }
                            }
                            "t" | "T" => {
                                if let Some(ref mut ws) = self.workspace {
                                    ws.create_untitled_tab();
                                    self.update_window_title();
                                }
                            }
                            "o" | "O" => {
                                if alt {
                                    if let Some(ref mut ws) = self.workspace {
                                        ws.left_panel_scroll_y_px = 0.0;
                                        ws.project_search.active_field = SearchInputField::None;
                                        ws.sidebar_visible = true;
                                        ws.docks.active_left_panel = "onetext.outline".into();
                                        ws.persist_now();
                                    }
                                } else if shift {
                                    if let Some(ref mut ws) = self.workspace {
                                        ws.prompt_project_manager();
                                    }
                                } else {
                                    self.trigger_native_folder_dialog();
                                    return;
                                }
                            }
                            "w" | "W" => {
                                if let Some(ref mut ws) = self.workspace {
                                    let id = ws.active_doc_id();
                                    ws.close_tab(id);
                                    self.update_window_title();
                                }
                            }
                            "s" | "S" => {
                                self.trigger_save_doc(shift);
                                return;
                            }
                            "=" | "+" => {
                                let img_zoomed = self
                                    .workspace
                                    .as_mut()
                                    .and_then(|ws| ws.active_doc_mut())
                                    .is_some_and(|d| d.adjust_image_zoom(1.25));
                                if !img_zoomed {
                                    self.logical_font_pt = (self.logical_font_pt + 1.0).min(42.0);
                                    if let Some(ref mut shaper) = self.shaper {
                                        shaper.set_font_size(
                                            (self.logical_font_pt * self.scale_factor as f32)
                                                .round(),
                                        );
                                    }
                                }
                            }
                            "-" | "_" => {
                                let img_zoomed = self
                                    .workspace
                                    .as_mut()
                                    .and_then(|ws| ws.active_doc_mut())
                                    .is_some_and(|d| d.adjust_image_zoom(0.80));
                                if !img_zoomed {
                                    self.logical_font_pt = (self.logical_font_pt - 1.0).max(9.0);
                                    if let Some(ref mut shaper) = self.shaper {
                                        shaper.set_font_size(
                                            (self.logical_font_pt * self.scale_factor as f32)
                                                .round(),
                                        );
                                    }
                                }
                            }
                            "0" => {
                                let img_reset = self
                                    .workspace
                                    .as_mut()
                                    .and_then(|ws| ws.active_doc_mut())
                                    .is_some_and(|d| d.set_image_zoom(None));
                                if !img_reset {
                                    self.logical_font_pt = BASE_FONT_SIZE_PT;
                                    if let Some(ref mut shaper) = self.shaper {
                                        shaper.set_font_size(
                                            (self.logical_font_pt * self.scale_factor as f32)
                                                .round(),
                                        );
                                    }
                                }
                            }
                            _ => shortcut_handled = false,
                        }

                        if shortcut_handled {
                            self.note_user_activity();
                            return;
                        }
                    }
                }

                // Standard Editing & Cursor Navigation
                let mut handled = true;
                if let Some(ref mut ws) = self.workspace {
                    let p_idx = ws.active_pane.min(ws.panes.len().saturating_sub(1));
                    let dm_snapshot = ws.panes.get(p_idx).map(|p| p.display_map.clone());
                    let page_rows = self
                        .last_ui
                        .panes
                        .iter()
                        .find(|p| p.pane_idx == p_idx)
                        .and_then(|pl| {
                            self.shaper
                                .as_ref()
                                .map(|s| (pl.rect.h / s.metrics().line_height_px) as i32)
                        })
                        .unwrap_or(28)
                        .max(1);

                    if let Some(doc) = ws.active_doc_mut()
                        && doc.is_text_editable()
                    {
                        match event.logical_key {
                            Key::Named(NamedKey::Escape) => doc.collapse_to_primary_cursor(),
                            Key::Named(NamedKey::ArrowLeft) => {
                                doc.move_cursors_horizontal(false, primary_mod, shift)
                            }
                            Key::Named(NamedKey::ArrowRight) => {
                                doc.move_cursors_horizontal(true, primary_mod, shift)
                            }
                            Key::Named(NamedKey::ArrowUp) => {
                                doc.move_cursors_vertical(shift, |r| {
                                    dm_snapshot
                                        .as_ref()
                                        .map_or_else(|| r.saturating_sub(1), |dm| dm.step_visible_row(r, -1))
                                })
                            }
                            Key::Named(NamedKey::ArrowDown) => {
                                let max_r = doc.buffer.line_count().saturating_sub(1);
                                doc.move_cursors_vertical(shift, |r| {
                                    dm_snapshot
                                        .as_ref()
                                        .map_or_else(|| (r + 1).min(max_r), |dm| dm.step_visible_row(r, 1))
                                })
                            }
                            Key::Named(NamedKey::PageUp) => {
                                doc.move_cursors_vertical(shift, |r| {
                                    dm_snapshot.as_ref().map_or_else(
                                        || r.saturating_sub(page_rows as u32),
                                        |dm| dm.step_visible_row(r, -page_rows),
                                    )
                                })
                            }
                            Key::Named(NamedKey::PageDown) => {
                                let max_r = doc.buffer.line_count().saturating_sub(1);
                                doc.move_cursors_vertical(shift, |r| {
                                    dm_snapshot.as_ref().map_or_else(
                                        || (r + page_rows as u32).min(max_r),
                                        |dm| dm.step_visible_row(r, page_rows),
                                    )
                                })
                            }
                            Key::Named(NamedKey::Home) => {
                                if primary_mod {
                                    doc.set_single_cursor(0);
                                } else {
                                    doc.move_cursors_line_boundary(false, shift);
                                }
                            }
                            Key::Named(NamedKey::End) => {
                                if primary_mod {
                                    doc.set_single_cursor(doc.buffer.len());
                                } else {
                                    doc.move_cursors_line_boundary(true, shift);
                                }
                            }
                            Key::Named(NamedKey::Backspace) => doc.backspace(primary_mod),
                            Key::Named(NamedKey::Delete) => doc.delete_forward(primary_mod),
                            Key::Named(NamedKey::Enter) => doc.insert_newline_with_indent(),
                            Key::Named(NamedKey::Tab) => {
                                if !doc.navigate_markdown_table_cell(!shift) {
                                    doc.insert_text("    ");
                                }
                            }
                            _ => handled = false,
                        }

                        if !handled
                            && !primary_mod
                            && !alt
                            && let Some(ref txt) = event.text
                        {
                            let clean: String = txt
                                .chars()
                                .filter(|&c| c >= ' ' && c != '\u{7f}')
                                .collect();
                            if !clean.is_empty() {
                                doc.insert_text(&clean);
                                handled = true;
                            }
                        }
                    }

                    if handled {
                        ws.refresh_slash_menu_trigger();
                    }
                }

                if handled {
                    self.ensure_active_cursor_visible();
                    self.note_user_activity();
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_pos_px = position;
                let mx = position.x as f32;
                let my = position.y as f32;

                // Cascading App Menu auto-switches active category on hover (Reference Image 2 UX!)
                if let AppOverlayMenu::AppMenu { active_category } = self.overlay_menu
                    && let Some((_, UiAction::HoverAppMenuCategory(cat))) = self
                        .last_ui
                        .hit_regions
                        .iter()
                        .rev()
                        .find(|(r, _)| r.contains(mx, my))
                    && *cat != active_category
                {
                    self.overlay_menu = AppOverlayMenu::AppMenu {
                        active_category: *cat,
                    };
                    if let Some(ref win) = self.window {
                        win.request_redraw();
                    }
                }

                // Scrollbar thumb dragging (horizontal & vertical)
                if let Some(drag) = self.scrollbar_drag.as_ref()
                    && let Some(pl) = self.last_ui.panes.iter().find(|p| p.pane_idx == drag.pane_idx).copied()
                    && let Some(ref mut ws) = self.workspace
                    && let Some(pane) = ws.panes.get_mut(drag.pane_idx)
                {
                    if drag.horizontal {
                        if let (Some(track), Some(thumb)) = (pl.h_scrollbar_track, pl.h_scrollbar_thumb) {
                            let travel = (track.w - thumb.w).max(1.0);
                            let prog = ((mx - drag.grab_offset_px - track.x) / travel).clamp(0.0, 1.0);
                            let max_sx = (pl.content_max_w - pl.visible_content_w).max(0.0);
                            pane.scroll_x_px = prog * max_sx;
                        }
                    } else if let (Some(track), Some(thumb)) = (pl.v_scrollbar_track, pl.v_scrollbar_thumb) {
                        let travel = (track.h - thumb.h).max(1.0);
                        let prog = ((my - drag.grab_offset_px - track.y) / travel).clamp(0.0, 1.0) as f64;
                        let max_sy = (pane.display_map.total_height_px() - (pl.rect.h as f64) * 0.5).max(0.0);
                        pane.scroll_y_px = prog * max_sy;
                    }
                    if let Some(ref win) = self.window {
                        win.request_redraw();
                    }
                    return;
                }

                // Update cursor icon based on hovered region
                if let Some(ref win) = self.window {
                    let over_scrollbar = self.last_ui.panes.iter().any(|p| {
                        p.h_scrollbar_track.is_some_and(|r| r.contains(mx, my))
                            || p.v_scrollbar_track.is_some_and(|r| r.contains(mx, my))
                    });
                    let over_button = self
                        .last_ui
                        .hit_regions
                        .iter()
                        .rev()
                        .find(|(r, _)| r.contains(mx, my))
                        .is_some_and(|(r, a)| {
                            let is_full_scrim = matches!(a, UiAction::CloseModal)
                                && r.x <= 1.0
                                && r.y <= 1.0
                                && r.w > 400.0
                                && r.h > 300.0;
                            !is_full_scrim
                                && !matches!(
                                    a,
                                    UiAction::DismissOverlayMenu | UiAction::ConsumeModalClick
                                )
                        });
                    let over_text_pane = self
                        .last_ui
                        .panes
                        .iter()
                        .any(|p| p.is_text_editor && p.rect.contains(mx, my));
                    let icon = if self.block_drag.is_some() {
                        CursorIcon::Grabbing
                    } else if over_scrollbar {
                        CursorIcon::Default
                    } else if over_button {
                        CursorIcon::Pointer
                    } else if over_text_pane && !self.overlay_menu.is_open() {
                        CursorIcon::Text
                    } else {
                        CursorIcon::Default
                    };
                    win.set_cursor(icon);
                }

                // Live Markdown Block Drag-and-Drop tracking (`⋮⋮`)
                if let Some(ref mut drag) = self.block_drag {
                    if let (Some(ws), Some(pl)) = (
                        self.workspace.as_ref(),
                        self.last_ui
                            .panes
                            .iter()
                            .find(|p| p.pane_idx == drag.pane_idx)
                            .copied(),
                    ) && let Some(pane) = ws.panes.get(drag.pane_idx)
                    {
                        let rel_y = (my - pl.rect.y).max(0.0) as f64 + pane.scroll_y_px;
                        let (row, _) = pane.display_map.row_at_pixel_y(rel_y);
                        drag.drop_target_row = row;
                    }
                    if let Some(ref win) = self.window {
                        win.request_redraw();
                    }
                    return;
                }

                // Mouse drag text selection
                if let Some(p_idx) = self.mouse_selecting_pane
                    && let Some(pl) = self.last_ui.panes.iter().find(|p| p.pane_idx == p_idx).copied()
                    && let Some(off) = self.screen_pos_to_doc_offset(pl, mx, my)
                    && let Some(ref mut ws) = self.workspace
                    && let Some(doc) = ws.active_doc_mut()
                {
                    let snap = doc.snapshot();
                    let idx = doc.primary_selection;
                    doc.selections[idx].head = snap.anchor_after(off);
                    self.ensure_active_cursor_visible();
                    self.note_user_activity();
                } else if self
                    .last_ui
                    .panes
                    .iter()
                    .any(|p| p.live_markdown && p.rect.contains(mx, my))
                    || self
                        .last_ui
                        .hit_regions
                        .iter()
                        .any(|(r, _)| r.contains(mx, my))
                {
                    // Redraw on hover for block gutter handles & interactive buttons
                    if let Some(ref win) = self.window {
                        win.request_redraw();
                    }
                }
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => match state {
                ElementState::Pressed => {
                    let mx = self.cursor_pos_px.x as f32;
                    let my = self.cursor_pos_px.y as f32;

                    // Check hit regions front-to-back (`rev()` so close buttons & floating popups take precedence!)
                    if let Some((_, action)) = self
                        .last_ui
                        .hit_regions
                        .iter()
                        .rev()
                        .find(|(r, _)| r.contains(mx, my))
                        .cloned()
                    {
                        self.dispatch_ui_action(action);
                        return;
                    }

                    // Check pane scrollbars before editor text hit-testing
                    for pl in self.last_ui.panes.iter().copied() {
                        if let (Some(track), Some(thumb)) = (pl.h_scrollbar_track, pl.h_scrollbar_thumb)
                            && track.contains(mx, my)
                        {
                            let grab = if thumb.contains(mx, my) {
                                mx - thumb.x
                            } else {
                                thumb.w * 0.5
                            };
                            if let Some(ref mut ws) = self.workspace
                                && let Some(pane) = ws.panes.get_mut(pl.pane_idx)
                            {
                                let travel = (track.w - thumb.w).max(1.0);
                                let prog = ((mx - grab - track.x) / travel).clamp(0.0, 1.0);
                                let max_sx = (pl.content_max_w - pl.visible_content_w).max(0.0);
                                pane.scroll_x_px = prog * max_sx;
                            }
                            self.scrollbar_drag = Some(ScrollbarDragSession {
                                pane_idx: pl.pane_idx,
                                horizontal: true,
                                grab_offset_px: grab,
                            });
                            self.note_user_activity();
                            return;
                        }
                        if let (Some(track), Some(thumb)) = (pl.v_scrollbar_track, pl.v_scrollbar_thumb)
                            && track.contains(mx, my)
                        {
                            let grab = if thumb.contains(mx, my) {
                                my - thumb.y
                            } else {
                                thumb.h * 0.5
                            };
                            if let Some(ref mut ws) = self.workspace
                                && let Some(pane) = ws.panes.get_mut(pl.pane_idx)
                            {
                                let travel = (track.h - thumb.h).max(1.0);
                                let prog = ((my - grab - track.y) / travel).clamp(0.0, 1.0) as f64;
                                let max_sy = (pane.display_map.total_height_px() - (pl.rect.h as f64) * 0.5).max(0.0);
                                pane.scroll_y_px = prog * max_sy;
                            }
                            self.scrollbar_drag = Some(ScrollbarDragSession {
                                pane_idx: pl.pane_idx,
                                horizontal: false,
                                grab_offset_px: grab,
                            });
                            self.note_user_activity();
                            return;
                        }
                    }

                    // Otherwise check if click landed inside an editor pane
                    if let Some(pl) = self
                        .last_ui
                        .panes
                        .iter()
                        .find(|p| p.rect.contains(mx, my))
                        .copied()
                    {
                        if let Some(ref mut ws) = self.workspace {
                            ws.active_pane = pl.pane_idx;
                            ws.slash_menu = None;
                            ws.terminal.input_focused = false;
                            ws.project_search.active_field = SearchInputField::None;
                        }
                        if pl.is_text_editor
                            && let Some(off) = self.screen_pos_to_doc_offset(pl, mx, my)
                        {
                            let now = Instant::now();
                            let is_double_click = self.last_click.is_some_and(|(t, pos)| {
                                now.duration_since(t) <= DOUBLE_CLICK_WINDOW
                                    && (pos.x - self.cursor_pos_px.x).abs() < 6.0
                                    && (pos.y - self.cursor_pos_px.y).abs() < 6.0
                            });
                            self.last_click = Some((now, self.cursor_pos_px));

                            let alt = self.modifiers.alt_key();
                            let shift = self.modifiers.shift_key();
                            if let Some(ref mut ws) = self.workspace
                                && let Some(doc) = ws.active_doc_mut()
                            {
                                if is_double_click {
                                    let wr = doc.buffer.word_range_at(off);
                                    doc.set_single_selection(wr.start, wr.end);
                                    self.mouse_selecting_pane = None;
                                } else if alt {
                                    doc.toggle_cursor_at(off);
                                    self.mouse_selecting_pane = None;
                                } else if shift {
                                    let snap = doc.snapshot();
                                    let idx = doc.primary_selection;
                                    doc.selections[idx].head = snap.anchor_after(off);
                                    self.mouse_selecting_pane = Some(pl.pane_idx);
                                } else {
                                    doc.set_single_cursor(off);
                                    self.mouse_selecting_pane = Some(pl.pane_idx);
                                }
                            }
                            self.note_user_activity();
                        }
                    }
                }
                ElementState::Released => {
                    self.mouse_selecting_pane = None;
                    self.scrollbar_drag = None;
                    if let Some(drag) = self.block_drag.take()
                        && let Some(ref mut ws) = self.workspace
                    {
                        ws.active_pane = drag.pane_idx.min(ws.panes.len().saturating_sub(1));
                        if let Some(doc) = ws.active_doc_mut() {
                            doc.move_markdown_block(drag.block_idx, drag.drop_target_row);
                        }
                        self.note_user_activity();
                    }
                }
            },
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Right,
                ..
            } => {
                let mx = self.cursor_pos_px.x as f32;
                let my = self.cursor_pos_px.y as f32;
                if let Some((_, target)) = self
                    .last_ui
                    .context_regions
                    .iter()
                    .rev()
                    .find(|(r, _)| r.contains(mx, my))
                    .cloned()
                {
                    if let Some(ref mut ws) = self.workspace {
                        match &target {
                            ContextTarget::File(p) | ContextTarget::Folder { path: p, .. } => {
                                ws.file_tree.selected_path = Some(p.clone());
                            }
                            ContextTarget::EditorPane { pane_idx } => {
                                ws.active_pane = *pane_idx;
                            }
                            _ => {}
                        }
                    }
                    self.overlay_menu = AppOverlayMenu::ContextMenu {
                        x: mx,
                        y: my,
                        target,
                    };
                    self.note_user_activity();
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let mx = self.cursor_pos_px.x as f32;
                let my = self.cursor_pos_px.y as f32;
                let (Some(ws), Some(shaper)) = (self.workspace.as_mut(), self.shaper.as_ref())
                else {
                    return;
                };
                let metrics = shaper.metrics();
                let (mut dx, mut dy) = match delta {
                    MouseScrollDelta::LineDelta(lx, ly) => (
                        -lx * metrics.cell_width_px * 3.0,
                        -(ly as f64) * (metrics.line_height_px as f64) * 3.0,
                    ),
                    MouseScrollDelta::PixelDelta(px) => (-px.x as f32, -px.y),
                };
                if self.modifiers.shift_key() && dx.abs() < 0.01 && dy.abs() > 0.01 {
                    dx = dy as f32;
                    dy = 0.0;
                }

                // 1. Scroll Bottom Dock (`Terminal` output scrollback) if hovered — never leak wheel to editor!
                if let Some(bd_rect) = self.last_ui.bottom_dock_rect
                    && bd_rect.contains(mx, my)
                {
                    if ws.docks.active_bottom_panel == "onetext.terminal" {
                        let line_step = (dy / (metrics.line_height_px as f64).max(12.0)).round() as isize;
                        if line_step != 0 {
                            let max_off = ws.terminal.output_lines.len().saturating_sub(1);
                            // `dy < 0` means wheel up -> increase `scroll_offset_lines` into older output
                            let next = (ws.terminal.scroll_offset_lines as isize - line_step)
                                .clamp(0, max_off as isize)
                                as usize;
                            ws.terminal.scroll_offset_lines = next;
                            if let Some(ref win) = self.window {
                                win.request_redraw();
                            }
                        }
                    }
                    return;
                }

                // 2. Consume wheel inside Right Dock if hovered
                if let Some(rd_rect) = self.last_ui.right_dock_rect
                    && rd_rect.contains(mx, my)
                {
                    return;
                }

                // 3. Scroll Left Dock if hovered (Explorer file tree, Maven modules, or Extensions list)
                if let Some(sb_rect) = self.last_ui.sidebar_rect
                    && sb_rect.contains(mx, my)
                {
                    if ws.docks.active_left_panel == "onetext.explorer" {
                        let row_h = (metrics.line_height_px * 1.20).round();
                        let max_sb =
                            ((ws.file_tree.entries().len() as f32) * row_h - sb_rect.h * 0.5)
                                .max(0.0);
                        ws.file_tree.scroll_y_px =
                            (ws.file_tree.scroll_y_px + dy as f32).clamp(0.0, max_sb);
                        if let Some(ref win) = self.window {
                            win.request_redraw();
                        }
                    } else if ws.docks.active_left_panel == "onetext.search" {
                        let max_sc = ((ws.project_search.hits.len() as f32) * 48.0
                            - sb_rect.h * 0.4)
                            .max(0.0);
                        ws.project_search.scroll_y_px =
                            (ws.project_search.scroll_y_px + dy as f32).clamp(0.0, max_sc);
                        if let Some(ref win) = self.window {
                            win.request_redraw();
                        }
                    } else if matches!(
                        ws.docks.active_left_panel.as_str(),
                        "onetext.outline" | "onetext.maven" | "onetext.extensions"
                    ) {
                        ws.left_panel_scroll_y_px =
                            (ws.left_panel_scroll_y_px + dy as f32).clamp(0.0, 2400.0);
                        if let Some(ref win) = self.window {
                            win.request_redraw();
                        }
                    }
                    return;
                }

                // Scroll hovered (or active) Editor Pane
                let target_pane = self
                    .last_ui
                    .panes
                    .iter()
                    .find(|p| p.rect.contains(mx, my))
                    .copied()
                    .or_else(|| {
                        self.last_ui
                            .panes
                            .iter()
                            .find(|p| p.pane_idx == ws.active_pane)
                            .copied()
                    });

                if let Some(pl) = target_pane {
                    if !pl.is_text_editor {
                        // Smooth MouseWheel zoom inside GPU Image Preview tab!
                        if let Some(doc_id) = ws.panes.get(pl.pane_idx).map(|p| p.doc_id)
                            && let Some(doc) = ws.doc_mut(doc_id)
                            && dy.abs() > 0.1
                            && doc.adjust_image_zoom(if dy < 0.0 { 1.12 } else { 0.89 })
                            && let Some(ref win) = self.window
                        {
                            win.request_redraw();
                        }
                        return;
                    }
                    if let Some(pane) = ws.panes.get_mut(pl.pane_idx) {
                        let max_y = (pane.display_map.total_height_px() - (pl.rect.h as f64) * 0.5)
                            .max(0.0);
                        pane.scroll_y_px = (pane.scroll_y_px + dy).clamp(0.0, max_y);

                        let max_x = (pl.content_max_w - pl.visible_content_w).max(0.0);
                        if max_x > 0.0 || pane.scroll_x_px > 0.0 {
                            pane.scroll_x_px = (pane.scroll_x_px + dx).clamp(0.0, max_x);
                        }
                        // Manual user scrolling exits Follow Mode cleanly
                        if dy.abs() > 0.5
                            && let Some(doc_id) = Some(pane.doc_id)
                            && let Some(doc) = ws.doc_mut(doc_id)
                            && let Some(ref mut c) = doc.collab
                            && c.follow_peer_id.is_some()
                        {
                            c.follow_peer_id = None;
                            ws.status_notice = Some("已退出视角跟随".into());
                        }
                        if let Some(ref win) = self.window {
                            win.request_redraw();
                        }
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                self.render_now(event_loop);
            }
            _ => {}
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(ref mut ws) = self.workspace {
            ws.shutdown_all_collab();
            ws.persist_now();
        }
        // Drop GPU renderer & swapchain surface BEFORE winit closes the Wayland/X11 display connection!
        self.renderer = None;
        self.window = None;
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.pending_quit {
            event_loop.exit();
            return;
        }
        let now = Instant::now();

        // Stream live background command output or async workspace search results
        if let Some(ref mut ws) = self.workspace {
            let term_updated = ws.terminal.poll_output();
            let search_updated = ws.project_search.poll_results();
            if (term_updated || search_updated)
                && let Some(ref win) = self.window
            {
                win.request_redraw();
            }
            if ws.terminal.running || ws.project_search.searching {
                event_loop.set_control_flow(ControlFlow::WaitUntil(
                    now + Duration::from_millis(35),
                ));
                return;
            }
        }
        if !self.focused || now.duration_since(self.last_input_time) >= CURSOR_BLINK_IDLE_STOP {
            if !self.cursor_visible && self.focused {
                self.cursor_visible = true;
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        }

        if now >= self.next_blink_deadline {
            self.cursor_visible = !self.cursor_visible;
            self.next_blink_deadline = now + CURSOR_BLINK_INTERVAL;
            if let Some(ref win) = self.window {
                win.request_redraw();
            }
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(self.next_blink_deadline));
    }
}

fn main() {
    install_crash_diagnostic_hook();
    let boot_start = Instant::now();
    let opts = CliOptions::parse();

    if opts.install_desktop {
        if let Err(err) = install_cross_platform_desktop_launcher() {
            eprintln!("安装桌面图标失败: {err}");
            std::process::exit(1);
        }
        return;
    }

    if opts.bench_gpu {
        if let Err(err) = run_headless_gpu_benchmark(opts.target_path.as_deref()) {
            eprintln!("Headless GPU benchmark failed: {err}");
            std::process::exit(1);
        }
        return;
    }

    let event_loop = EventLoop::<AppUserEvent>::with_user_event()
        .build()
        .expect("Failed to create winit EventLoop");
    let proxy = event_loop.create_proxy();
    let mut app = OneTextApp::new(boot_start, &opts, proxy);
    if let Err(err) = event_loop.run_app(&mut app) {
        eprintln!("EventLoop exited with error: {err}");
        std::process::exit(1);
    }
}
