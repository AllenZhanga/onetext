//! Keyboard, shortcut, IME composition, and modal text input handlers for [`OneTextApp`].

use onetext_workspace::{SearchInputField, WorkspaceModal};
use winit::event::{Ime, KeyEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{Key, NamedKey};

use crate::ui_types::AppOverlayMenu;
use crate::{BASE_FONT_SIZE_PT, OneTextApp};

impl OneTextApp {
    pub(crate) fn handle_modal_key_input(&mut self, event: &winit::event::KeyEvent) -> bool {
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

    pub(crate) fn handle_ime_event(&mut self, ime: Ime) {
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

            if ws.terminal.input_focused
                && ws.docks.bottom_visible
                && ws.docks.active_bottom_panel == "onetext.terminal"
            {
                if let Ime::Commit(text) = ime {
                    ws.terminal.write_input(text.as_bytes());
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

    pub(crate) fn handle_keyboard_pressed(
        &mut self,
        event_loop: &ActiveEventLoop,
        event: KeyEvent,
    ) {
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

        // Route interactive PTY keyboard input directly to the bottom Terminal shell when focused.
        if let Some(ref mut ws) = self.workspace
            && ws.terminal.input_focused
            && ws.docks.bottom_visible
            && ws.docks.active_bottom_panel == "onetext.terminal"
        {
            let is_ctrl_j = primary_mod
                && !alt
                && !shift
                && matches!(event.logical_key, Key::Character(ref s) if s.eq_ignore_ascii_case("j"));
            let is_cmd_q = self.modifiers.super_key()
                && !alt
                && !shift
                && matches!(event.logical_key, Key::Character(ref s) if s.eq_ignore_ascii_case("q"));
            if !is_ctrl_j && !is_cmd_q {
                let is_paste = (self.modifiers.super_key()
                    && !alt
                    && !shift
                    && matches!(event.logical_key, Key::Character(ref s) if s.eq_ignore_ascii_case("v")))
                    || (self.modifiers.control_key()
                        && shift
                        && !alt
                        && matches!(event.logical_key, Key::Character(ref s) if s.eq_ignore_ascii_case("v")));
                let is_copy = (self.modifiers.super_key()
                    && !alt
                    && !shift
                    && matches!(event.logical_key, Key::Character(ref s) if s.eq_ignore_ascii_case("c")))
                    || (self.modifiers.control_key()
                        && shift
                        && !alt
                        && matches!(event.logical_key, Key::Character(ref s) if s.eq_ignore_ascii_case("c")));
                let is_clear = self.modifiers.super_key()
                    && !alt
                    && !shift
                    && matches!(event.logical_key, Key::Character(ref s) if s.eq_ignore_ascii_case("k"));

                if is_paste {
                    let (txt, _) = ws.clipboard.get_text();
                    if !txt.is_empty() {
                        let payload = if ws.terminal.bracketed_paste() {
                            format!("\x1b[200~{txt}\x1b[201~")
                        } else {
                            txt
                        };
                        ws.terminal.write_input(payload.as_bytes());
                    }
                    self.note_user_activity();
                    return;
                }
                if is_copy {
                    let text = ws.terminal.visible_text();
                    ws.clipboard.set_text(text, false);
                    ws.status_notice = Some("已复制终端当前屏幕内容".into());
                    self.note_user_activity();
                    return;
                }
                if is_clear {
                    ws.terminal.clear_output();
                    self.note_user_activity();
                    return;
                }

                // Pure Ctrl+<letter> (no Cmd/Alt/Shift) -> ASCII control code (`0x01..=0x1A`)
                if self.modifiers.control_key() && !self.modifiers.super_key() && !alt && !shift
                    && let Key::Character(ref s) = event.logical_key
                    && s.len() == 1
                {
                    let b = s.as_bytes()[0].to_ascii_lowercase();
                    if b.is_ascii_lowercase() {
                        ws.terminal.write_input(&[b - b'a' + 1]);
                        self.note_user_activity();
                        return;
                    }
                    match b {
                        b'[' => {
                            ws.terminal.write_input(b"\x1b");
                            self.note_user_activity();
                            return;
                        }
                        b'\\' => {
                            ws.terminal.write_input(b"\x1c");
                            self.note_user_activity();
                            return;
                        }
                        b']' => {
                            ws.terminal.write_input(b"\x1d");
                            self.note_user_activity();
                            return;
                        }
                        b' ' => {
                            ws.terminal.write_input(&[0x00]);
                            self.note_user_activity();
                            return;
                        }
                        _ => {}
                    }
                }

                if !self.modifiers.control_key() && !self.modifiers.super_key() {
                    let app_cur = ws.terminal.application_cursor();
                    let seq: Option<&[u8]> = match event.logical_key {
                        Key::Named(NamedKey::Enter) => Some(b"\r"),
                        Key::Named(NamedKey::Backspace) => Some(b"\x7f"),
                        Key::Named(NamedKey::Tab) if shift => Some(b"\x1b[Z"),
                        Key::Named(NamedKey::Tab) => Some(b"\t"),
                        Key::Named(NamedKey::Escape) => Some(b"\x1b"),
                        Key::Named(NamedKey::ArrowUp) => {
                            Some(if app_cur { b"\x1bOA" } else { b"\x1b[A" })
                        }
                        Key::Named(NamedKey::ArrowDown) => {
                            Some(if app_cur { b"\x1bOB" } else { b"\x1b[B" })
                        }
                        Key::Named(NamedKey::ArrowRight) => {
                            Some(if app_cur { b"\x1bOC" } else { b"\x1b[C" })
                        }
                        Key::Named(NamedKey::ArrowLeft) => {
                            Some(if app_cur { b"\x1bOD" } else { b"\x1b[D" })
                        }
                        Key::Named(NamedKey::Home) => {
                            Some(if app_cur { b"\x1bOH" } else { b"\x1b[H" })
                        }
                        Key::Named(NamedKey::End) => {
                            Some(if app_cur { b"\x1bOF" } else { b"\x1b[F" })
                        }
                        Key::Named(NamedKey::PageUp) => Some(b"\x1b[5~"),
                        Key::Named(NamedKey::PageDown) => Some(b"\x1b[6~"),
                        Key::Named(NamedKey::Insert) => Some(b"\x1b[2~"),
                        Key::Named(NamedKey::Delete) => Some(b"\x1b[3~"),
                        Key::Named(NamedKey::Space) => {
                            if alt {
                                Some(b"\x1b ")
                            } else {
                                Some(b" ")
                            }
                        }
                        _ => None,
                    };
                    if let Some(bytes) = seq {
                        ws.terminal.write_input(bytes);
                        self.note_user_activity();
                        return;
                    }
                    if let Some(ref txt) = event.text {
                        let clean: String =
                            txt.chars().filter(|&c| c >= ' ' && c != '\u{7f}').collect();
                        if !clean.is_empty() {
                            if alt {
                                ws.terminal.write_input(b"\x1b");
                            }
                            ws.terminal.write_input(clean.as_bytes());
                            self.note_user_activity();
                            return;
                        }
                    }
                }
                return;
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
                            let id = ws.active_doc_id();
                            let mut cb = std::mem::take(&mut ws.clipboard);
                            if let Some(doc) = ws.doc(id) {
                                doc.copy_to_clipboard(&mut cb);
                            }
                            ws.clipboard = cb;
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
                                shaper.set_font_size(self.logical_font_pt.round());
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
                                shaper.set_font_size(self.logical_font_pt.round());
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
                                shaper.set_font_size(self.logical_font_pt.round());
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
}
