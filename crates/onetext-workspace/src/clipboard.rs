/// Cross-platform system clipboard wrapper (`arboard` Wayland / X11 / macOS / Win32)
/// with lazy initialization (`0ms` startup impact), in-process fallback mirror, and full-line cut/copy metadata.
#[derive(Default)]
pub struct ClipboardHub {
    os_clipboard: Option<arboard::Clipboard>,
    init_attempted: bool,
    local_text: String,
    is_line_wise: bool,
}

impl ClipboardHub {
    pub fn new() -> Self {
        Self::default()
    }

    fn ensure_os(&mut self) -> Option<&mut arboard::Clipboard> {
        if !self.init_attempted {
            self.init_attempted = true;
            self.os_clipboard = arboard::Clipboard::new().ok();
        }
        self.os_clipboard.as_mut()
    }

    /// Writes `text` to the OS clipboard and records whether it came from an unselected whole-line `Ctrl+C`/`Ctrl+X`.
    pub fn set_text(&mut self, text: String, is_line_wise: bool) {
        self.local_text.clone_from(&text);
        self.is_line_wise = is_line_wise;
        if let Some(cb) = self.ensure_os() {
            let _ = cb.set_text(text);
        }
    }

    /// Reads text from the OS clipboard (falling back to the local mirror in headless environments).
    /// Returns `(text, is_line_wise)`.
    pub fn get_text(&mut self) -> (String, bool) {
        let local_snapshot = self.local_text.clone();
        let line_flag = self.is_line_wise;
        if let Some(cb) = self.ensure_os()
            && let Ok(os_txt) = cb.get_text()
            && !os_txt.is_empty()
        {
            let still_same = os_txt == local_snapshot;
            self.local_text.clone_from(&os_txt);
            if !still_same {
                self.is_line_wise = false;
            }
            return (os_txt, still_same && line_flag);
        }
        (self.local_text.clone(), self.is_line_wise)
    }
}
