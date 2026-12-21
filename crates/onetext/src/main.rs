#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod action_dispatch;
mod chrome;
mod collab_modal;
mod docks;
mod input_keyboard;
mod input_mouse;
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
mod ui_layout;
mod ui_types;
mod viewer;

use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use onetext_display_map::compute_line_wrap_ranges;
use onetext_gpu::{
    FontSet, GpuRenderer, PrewarmedGpu, SceneBatch, TextShaper, default_cache_dir, wgpu,
};
use onetext_workspace::{TAB_SPACES, Workspace, WorkspaceModal, default_config_dir};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::ModifiersState;
use winit::window::{Window, WindowAttributes, WindowId};

use crate::platform_os::{
    AppUserEvent, install_crash_diagnostic_hook, install_cross_platform_desktop_launcher,
    load_embedded_window_icon,
};
use crate::scene::WorkspaceSceneBuilder;
use crate::telemetry::{current_memory_stats, current_rss_mb, run_headless_gpu_benchmark};
use crate::ui_types::{AppOverlayMenu, FrameUiOutput, TelemetryHud};

pub(crate) const BASE_FONT_SIZE_PT: f32 = 15.0;
const CURSOR_BLINK_INTERVAL: Duration = Duration::from_millis(530);
const CURSOR_BLINK_IDLE_STOP: Duration = Duration::from_secs(5);
const RSS_SAMPLE_INTERVAL: Duration = Duration::from_secs(2);
pub(crate) const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(360);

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

pub(crate) struct BlockDragSession {
    pub(crate) pane_idx: usize,
    pub(crate) block_idx: usize,
    pub(crate) drop_target_row: u32,
}

pub(crate) struct ScrollbarDragSession {
    pub(crate) pane_idx: usize,
    pub(crate) horizontal: bool,
    pub(crate) grab_offset_px: f32,
}

pub(crate) struct OneTextApp {
    boot_start: Instant,
    bench_startup: bool,
    cache_dir: PathBuf,
    pub(crate) event_proxy: EventLoopProxy<AppUserEvent>,
    initial_collab_url: Option<String>,
    boot_payload: ParallelBootPayload,

    // `renderer` MUST precede `window` so `wgpu::Surface` drops before the native Wayland/X11 window!
    pub(crate) renderer: Option<GpuRenderer>,
    pub(crate) window: Option<Arc<Window>>,
    pub(crate) shaper: Option<TextShaper>,
    pub(crate) workspace: Option<Workspace>,
    scene_builder: WorkspaceSceneBuilder,
    scene_batch: SceneBatch,
    pub(crate) last_ui: FrameUiOutput,

    pub(crate) logical_font_pt: f32,
    pub(crate) scale_factor: f64,
    pub(crate) modifiers: ModifiersState,
    pub(crate) cursor_pos_logical: LogicalPosition<f64>,
    pub(crate) mouse_selecting_pane: Option<usize>,
    pub(crate) block_drag: Option<BlockDragSession>,
    pub(crate) scrollbar_drag: Option<ScrollbarDragSession>,
    pub(crate) overlay_menu: AppOverlayMenu,
    pub(crate) pending_quit: bool,
    pub(crate) last_click: Option<(Instant, LogicalPosition<f64>)>,
    pub(crate) focused: bool,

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
            cursor_pos_logical: LogicalPosition::new(0.0, 0.0),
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

    pub(crate) fn note_user_activity(&mut self) {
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

    pub(crate) fn update_window_title(&self) {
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
        let (vw, vh) = renderer.logical_viewport_size();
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
            mouse_x: self.cursor_pos_logical.x as f32,
            mouse_y: self.cursor_pos_logical.y as f32,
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
                LogicalPosition::new(cx as f64, cy as f64),
                LogicalSize::new((cell_w as f64).max(2.0), (clh as f64).max(14.0)),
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

    pub(crate) fn ensure_active_cursor_visible(&mut self) {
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
            AppUserEvent::FilePicked(path) => {
                if let Some(ref mut ws) = self.workspace {
                    ws.modal = WorkspaceModal::None;
                    if let Err(e) = ws.open_or_focus_file(path) {
                        ws.status_notice = Some(e);
                    } else {
                        ws.status_notice = None;
                    }
                }
                self.update_window_title();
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
            AppUserEvent::TerminalWakeup => {
                let mut should_redraw = false;
                if let Some(ref mut ws) = self.workspace {
                    should_redraw = ws.terminal.poll_output();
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
        self.scale_factor = window.scale_factor().max(0.5);

        let (mut shaper, workspace) = self
            .boot_payload
            .content_task
            .take()
            .expect("content_task")
            .join()
            .expect("content_task panicked")
            .expect("Failed to initialize fonts or workspace");

        shaper.set_scale_factor(self.scale_factor as f32);
        shaper.set_font_size(self.logical_font_pt.round());
        shaper.warm_ascii();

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
        let term_proxy = self.event_proxy.clone();
        ws.terminal.set_wakeup(Arc::new(move || {
            let _ = term_proxy.send_event(AppUserEvent::TerminalWakeup);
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
            WindowEvent::DroppedFile(path) => {
                if let Some(ref mut ws) = self.workspace {
                    ws.modal = WorkspaceModal::None;
                    if path.is_dir() {
                        let _ = ws.add_project_dir(path);
                    } else if let Err(e) = ws.open_or_focus_file(path) {
                        ws.status_notice = Some(e);
                    }
                }
                self.update_window_title();
                self.note_user_activity();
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
                self.scale_factor = scale_factor.max(0.5);
                if let Some(ref mut shaper) = self.shaper {
                    shaper.set_scale_factor(self.scale_factor as f32);
                    shaper.warm_ascii();
                }
                if let Some(ref mut renderer) = self.renderer {
                    renderer.set_scale_factor(self.scale_factor as f32);
                }
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(mods) => {
                self.modifiers = mods.state();
            }
            WindowEvent::Ime(ime) => self.handle_ime_event(ime),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                self.handle_keyboard_pressed(event_loop, event);
            }
            WindowEvent::CursorMoved { position, .. } => self.handle_cursor_moved(position),
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => self.handle_left_mouse(state),
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Right,
                ..
            } => self.handle_right_mouse_pressed(),
            WindowEvent::MouseWheel { delta, .. } => self.handle_mouse_wheel(delta),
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
            if ws.project_search.searching {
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
