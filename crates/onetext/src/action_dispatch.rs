//! UI Action dispatcher & OS dialog triggers for [`OneTextApp`].

use onetext_workspace::SearchInputField;
use onetext_workspace::WorkspaceModal;

use crate::platform_os::{
    spawn_native_file_picker, spawn_native_folder_picker, spawn_native_save_file_picker,
};
use crate::ui_types::{AppMenuCategory, AppOverlayMenu, ContextTarget, UiAction};
use crate::{BASE_FONT_SIZE_PT, BlockDragSession, OneTextApp};

impl OneTextApp {
    pub(crate) fn trigger_native_file_dialog(&mut self) {
        let start_dir = self
            .workspace
            .as_ref()
            .and_then(|ws| {
                ws.active_doc()
                    .and_then(|d| d.file_path.as_ref().and_then(|p| p.parent().map(std::path::Path::to_path_buf)))
                    .or_else(|| ws.file_tree.root().map(std::path::Path::to_path_buf))
            })
            .or_else(|| std::env::current_dir().ok());
        let proxy = self.event_proxy.clone();
        if let Some(ref mut ws) = self.workspace {
            ws.modal = WorkspaceModal::None;
            ws.status_notice = Some("正在打开系统文件选择窗口...".into());
        }
        spawn_native_file_picker(proxy, start_dir);
        self.note_user_activity();
    }

    pub(crate) fn trigger_native_folder_dialog(&mut self) {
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
    pub(crate) fn trigger_save_doc(&mut self, force_save_as: bool) {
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

    pub(crate) fn dispatch_ui_action(&mut self, action: UiAction) {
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
                if ws.sidebar_visible && ws.docks.active_left_panel == "onetext.maven" && !ws.maven.initialized {
                    ws.maven.refresh(ws.file_tree.projects());
                }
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
                ws.ensure_terminal_started();
                ws.terminal.input_focused = true;
            }
            UiAction::RestartTerminalShell => {
                let dir = ws.active_working_dir();
                ws.terminal.restart_shell(&dir);
                ws.terminal.input_focused = true;
            }
            UiAction::ClearTerminalOutput => {
                ws.terminal.clear_output();
            }
            UiAction::RefreshMavenExplorer => {
                ws.maven.refresh(ws.file_tree.projects());
                let count = ws.maven.projects.len();
                ws.status_notice = Some(format!("Maven 项目已刷新（共 {count} 个根项目）"));
            }
            UiAction::ToggleMavenNode(key) => {
                ws.maven.toggle_node(&key);
            }
            UiAction::ToggleMavenSkipTests => {
                ws.maven.skip_tests = !ws.maven.skip_tests;
            }
            UiAction::ToggleMavenOffline => {
                ws.maven.offline = !ws.maven.offline;
            }
            UiAction::ToggleMavenProfile(id) => {
                ws.maven.toggle_profile(&id);
            }
            UiAction::OpenMavenPom(path) => {
                if let Err(e) = ws.open_or_focus_file(path) {
                    ws.status_notice = Some(e);
                }
                self.update_window_title();
            }
            UiAction::RunMavenGoal {
                pom_path,
                dir,
                goal,
            } => {
                let (cmd, work_dir) = ws.maven.build_command(&pom_path, &dir, &goal);
                ws.run_terminal_command(&cmd, Some(work_dir));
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
            UiAction::PickFileNative => {
                self.trigger_native_file_dialog();
                return;
            }
            UiAction::PickFolderNative => {
                self.trigger_native_folder_dialog();
                return;
            }
            UiAction::ForceOpenAsText(doc_id) => {
                if let Err(e) = ws.force_open_doc_as_text(doc_id) {
                    ws.status_notice = Some(e);
                }
                self.update_window_title();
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
                        shaper.set_font_size(self.logical_font_pt.round());
                    }
                }
            }
            UiAction::ZoomReset => {
                let img_reset = ws.active_doc_mut().is_some_and(|d| d.set_image_zoom(None));
                if !img_reset {
                    self.logical_font_pt = BASE_FONT_SIZE_PT;
                    if let Some(ref mut shaper) = self.shaper {
                        shaper.set_font_size(self.logical_font_pt.round());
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

}
