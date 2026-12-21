//! Built-in Cross-Platform Interactive PTY `Terminal` Plugin Host.
//!
//! - Spawns a real interactive OS shell inside a pseudo-terminal (`portable-pty` ConPTY/POSIX PTY)
//!   with full ANSI / 256-color / TrueColor / alternate screen / scrollback emulation (`vt100`).
//! - Lazily starts only when the bottom Terminal dock is opened or a plugin (e.g. Maven) runs a command,
//!   preserving `< 15ms` cold-start TTFF and `0%` idle CPU (blocking reader thread wakes the UI only on output).
//! - Also auto-detects and launches external native OS GUI terminals (`Terminal.app` / `iTerm2` on macOS,
//!   `spinel-terminal` / `gnome-terminal` / `konsole` / `wezterm` / etc. on Linux, `wt.exe` / PowerShell on Windows).

use std::env;
use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

const DEFAULT_PTY_ROWS: u16 = 14;
const DEFAULT_PTY_COLS: u16 = 100;
const SCROLLBACK_LINES: usize = 2000;

#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NativeTerminalProgram {
    LinuxArg {
        bin: String,
        dir_flag: &'static str,
        equals_style: bool,
    },
    LinuxWezterm(String),
    LinuxPlain(String),
    MacApp(String),
    WindowsTerminal(String),
    WindowsShell(String),
}

/// Auto-detected operating system, shell, and native GUI terminal capability.
#[derive(Clone, Debug)]
pub struct DetectedTerminalEnv {
    pub os_label: String,
    pub shell_label: String,
    pub shell_program: String,
    pub native_terminal_label: String,
    program: NativeTerminalProgram,
}

impl DetectedTerminalEnv {
    pub fn detect() -> Self {
        #[cfg(target_os = "linux")]
        {
            Self::detect_linux()
        }
        #[cfg(target_os = "windows")]
        {
            Self::detect_windows()
        }
        #[cfg(target_os = "macos")]
        {
            Self::detect_macos()
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
        {
            Self {
                os_label: env::consts::OS.to_string(),
                shell_label: "sh".into(),
                shell_program: "/bin/sh".into(),
                native_terminal_label: "xterm".into(),
                program: NativeTerminalProgram::LinuxPlain("xterm".into()),
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn detect_linux() -> Self {
        let distro = std::fs::read_to_string("/etc/os-release")
            .ok()
            .and_then(|s| {
                s.lines()
                    .find_map(|l| l.strip_prefix("NAME="))
                    .map(|v| v.trim().trim_matches('"').to_string())
            })
            .filter(|s| !s.is_empty());

        let os_label = match distro {
            Some(d) if !d.eq_ignore_ascii_case("linux") => format!("Linux ({d})"),
            _ => "Linux".to_string(),
        };

        let shell_program = env::var("SHELL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "/bin/bash".into());
        let shell_label = Path::new(&shell_program)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("bash")
            .to_string();

        if let Ok(custom_term) = env::var("TERMINAL") {
            let trimmed = custom_term.trim();
            if !trimmed.is_empty() && command_in_path(trimmed) {
                let label = Path::new(trimmed)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(trimmed)
                    .to_string();
                return Self {
                    os_label,
                    shell_label,
                    shell_program,
                    native_terminal_label: label,
                    program: NativeTerminalProgram::LinuxPlain(trimmed.to_string()),
                };
            }
        }

        let candidates: [(&str, Option<(&'static str, bool)>); 13] = [
            ("spinel-terminal", Some(("--working-directory", false))),
            ("ptyxis", Some(("--working-directory", true))),
            ("kgx", Some(("--working-directory", true))),
            ("gnome-terminal", Some(("--working-directory", true))),
            ("konsole", Some(("--workdir", false))),
            ("xfce4-terminal", Some(("--working-directory", true))),
            ("alacritty", Some(("--working-directory", false))),
            ("kitty", Some(("--directory", false))),
            ("foot", Some(("--working-directory", true))),
            ("tilix", Some(("--working-directory", true))),
            ("mate-terminal", Some(("--working-directory", true))),
            ("x-terminal-emulator", None),
            ("xterm", None),
        ];

        if command_in_path("wezterm") && !command_in_path("spinel-terminal") {
            return Self {
                os_label,
                shell_label,
                shell_program,
                native_terminal_label: "WezTerm".into(),
                program: NativeTerminalProgram::LinuxWezterm("wezterm".into()),
            };
        }

        for (bin, flag_spec) in candidates {
            if command_in_path(bin) {
                let program = match flag_spec {
                    Some((dir_flag, equals_style)) => NativeTerminalProgram::LinuxArg {
                        bin: bin.to_string(),
                        dir_flag,
                        equals_style,
                    },
                    None => NativeTerminalProgram::LinuxPlain(bin.to_string()),
                };
                return Self {
                    os_label,
                    shell_label,
                    shell_program,
                    native_terminal_label: bin.to_string(),
                    program,
                };
            }
        }

        Self {
            os_label,
            shell_label,
            shell_program,
            native_terminal_label: "系统默认终端".into(),
            program: NativeTerminalProgram::LinuxPlain("x-terminal-emulator".into()),
        }
    }

    #[cfg(target_os = "windows")]
    fn detect_windows() -> Self {
        let os_label = "Windows".to_string();
        let (shell_label, shell_program) = if command_in_path("pwsh.exe") {
            ("PowerShell 7".to_string(), "pwsh.exe".to_string())
        } else if command_in_path("powershell.exe") {
            ("PowerShell".to_string(), "powershell.exe".to_string())
        } else {
            let comspec = env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into());
            ("CMD".to_string(), comspec)
        };

        if command_in_path("wt.exe") {
            Self {
                os_label,
                shell_label,
                shell_program,
                native_terminal_label: "Windows Terminal (wt.exe)".into(),
                program: NativeTerminalProgram::WindowsTerminal("wt.exe".into()),
            }
        } else {
            Self {
                os_label,
                shell_label: shell_label.clone(),
                shell_program: shell_program.clone(),
                native_terminal_label: format!("{shell_label} ({shell_program})"),
                program: NativeTerminalProgram::WindowsShell(shell_program),
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn detect_macos() -> Self {
        let os_label = "macOS".to_string();
        let shell_program = env::var("SHELL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "/bin/zsh".into());
        let shell_label = Path::new(&shell_program)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("zsh")
            .to_string();

        let (native_terminal_label, app_name) = if Path::new("/Applications/iTerm.app").exists() {
            ("iTerm2 (iTerm.app)".to_string(), "iTerm".to_string())
        } else {
            ("Terminal.app".to_string(), "Terminal".to_string())
        };

        Self {
            os_label,
            shell_label,
            shell_program,
            native_terminal_label,
            program: NativeTerminalProgram::MacApp(app_name),
        }
    }
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
fn command_in_path(program: &str) -> bool {
    let p = Path::new(program);
    if p.is_absolute() {
        return p.is_file();
    }
    let Some(paths) = env::var_os("PATH") else {
        return false;
    };
    for dir in env::split_paths(&paths) {
        let candidate = dir.join(program);
        if candidate.is_file() {
            return true;
        }
        #[cfg(target_os = "windows")]
        if !program.ends_with(".exe") && dir.join(format!("{program}.exe")).is_file() {
            return true;
        }
    }
    false
}

struct PtySession {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
    parser: Arc<Mutex<vt100::Parser>>,
    dirty: Arc<AtomicBool>,
    exited: Arc<AtomicBool>,
    rows: u16,
    cols: u16,
    cwd: PathBuf,
}

impl Drop for PtySession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl PtySession {
    fn spawn(
        env_info: &DetectedTerminalEnv,
        cwd: &Path,
        rows: u16,
        cols: u16,
        wakeup: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Result<Self, String> {
        let target_dir = resolve_valid_cwd(cwd);
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("无法创建伪终端 (PTY): {e}"))?;

        let mut cmd = CommandBuilder::new(&env_info.shell_program);
        cmd.cwd(&target_dir);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        if env::var_os("LANG").is_none() {
            cmd.env("LANG", "en_US.UTF-8");
        }

        // On macOS, launch login shell when started from `.app` bundle so Homebrew/Java/Maven PATH is loaded
        #[cfg(target_os = "macos")]
        {
            let lower = env_info.shell_label.to_ascii_lowercase();
            if lower.contains("zsh") || lower.contains("bash") || lower.contains("sh") {
                cmd.arg("-l");
            }
        }

        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("启动 Shell ({}) 失败: {e}", env_info.shell_program))?;
        drop(pair.slave);

        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| format!("获取 PTY 读取通道失败: {e}"))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| format!("获取 PTY 写入通道失败: {e}"))?;

        let nz_rows = NonZeroU16::new(rows.max(1)).unwrap_or(NonZeroU16::MIN);
        let nz_cols = NonZeroU16::new(cols.max(1)).unwrap_or(NonZeroU16::MIN);
        let parser = Arc::new(Mutex::new(vt100::Parser::new(
            nz_rows,
            nz_cols,
            SCROLLBACK_LINES,
        )));
        let dirty = Arc::new(AtomicBool::new(true));
        let exited = Arc::new(AtomicBool::new(false));

        let parser_bg = Arc::clone(&parser);
        let dirty_bg = Arc::clone(&dirty);
        let exited_bg = Arc::clone(&exited);

        std::thread::Builder::new()
            .name("onetext-pty-reader".into())
            .spawn(move || {
                let mut buf = [0u8; 8192];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            if let Ok(mut p) = parser_bg.lock() {
                                p.process(&buf[..n]);
                            }
                            dirty_bg.store(true, Ordering::Release);
                            if let Some(ref cb) = wakeup {
                                cb();
                            }
                        }
                        Err(_) => break,
                    }
                }
                exited_bg.store(true, Ordering::Release);
                dirty_bg.store(true, Ordering::Release);
                if let Some(ref cb) = wakeup {
                    cb();
                }
            })
            .map_err(|e| format!("启动 PTY 读取线程失败: {e}"))?;

        Ok(Self {
            master: pair.master,
            writer,
            child,
            parser,
            dirty,
            exited,
            rows,
            cols,
            cwd: target_dir,
        })
    }
}

fn resolve_valid_cwd(cwd: &Path) -> PathBuf {
    if cwd.is_dir() {
        cwd.to_path_buf()
    } else {
        env::current_dir()
            .or_else(|_| env::var("HOME").map(PathBuf::from))
            .unwrap_or_else(|_| PathBuf::from("."))
    }
}

fn shell_escape_cd(dir: &Path) -> String {
    #[cfg(target_os = "windows")]
    {
        format!("cd /d \"{}\"", dir.to_string_lossy().replace('"', ""))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let s = dir.to_string_lossy();
        format!("cd '{}'", s.replace('\'', "'\\''"))
    }
}

/// Live runtime state for the built-in interactive PTY `Terminal` bottom dock plugin.
pub struct TerminalPluginHost {
    pub env: DetectedTerminalEnv,
    pub input_focused: bool,
    /// Lines scrolled up from the live bottom (`0` = pinned to live prompt).
    pub scroll_offset_lines: usize,
    pub current_cwd: PathBuf,
    pub last_error: Option<String>,
    rows: u16,
    cols: u16,
    wakeup: Option<Arc<dyn Fn() + Send + Sync>>,
    session: Option<PtySession>,
}

impl Default for TerminalPluginHost {
    fn default() -> Self {
        Self::new()
    }
}

impl TerminalPluginHost {
    pub fn new() -> Self {
        let env = DetectedTerminalEnv::detect();
        Self {
            env,
            input_focused: false,
            scroll_offset_lines: 0,
            current_cwd: resolve_valid_cwd(Path::new(".")),
            last_error: None,
            rows: DEFAULT_PTY_ROWS,
            cols: DEFAULT_PTY_COLS,
            wakeup: None,
            session: None,
        }
    }

    pub fn set_wakeup(&mut self, cb: Arc<dyn Fn() + Send + Sync>) {
        self.wakeup = Some(cb);
    }

    #[inline]
    pub fn is_alive(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|s| !s.exited.load(Ordering::Acquire))
    }

    #[inline]
    pub fn grid_size(&self) -> (u16, u16) {
        (self.rows, self.cols)
    }

    /// Lazily spawns the interactive shell PTY if not running (or exited).
    pub fn ensure_started(&mut self, cwd: &Path) {
        if self.is_alive() {
            return;
        }
        self.restart_shell(cwd);
    }

    /// Tears down any existing shell session and starts a fresh interactive shell in `cwd`.
    pub fn restart_shell(&mut self, cwd: &Path) {
        let target_dir = resolve_valid_cwd(cwd);
        self.session = None;
        self.scroll_offset_lines = 0;
        self.current_cwd = target_dir.clone();
        match PtySession::spawn(
            &self.env,
            &target_dir,
            self.rows,
            self.cols,
            self.wakeup.clone(),
        ) {
            Ok(sess) => {
                self.last_error = None;
                self.session = Some(sess);
            }
            Err(e) => {
                self.last_error = Some(e);
            }
        }
    }

    /// Resizes the active PTY (`TIOCSWINSZ`) and `vt100` screen buffer when the bottom dock changes size.
    pub fn resize_pty(&mut self, rows: u16, cols: u16) {
        let r = rows.clamp(4, 200);
        let c = cols.clamp(20, 400);
        self.rows = r;
        self.cols = c;
        if let Some(ref mut sess) = self.session
            && (sess.rows != r || sess.cols != c)
        {
            let _ = sess.master.resize(PtySize {
                rows: r,
                cols: c,
                pixel_width: 0,
                pixel_height: 0,
            });
            if let Ok(mut p) = sess.parser.lock() {
                let nz_r = NonZeroU16::new(r.max(1)).unwrap_or(NonZeroU16::MIN);
                let nz_c = NonZeroU16::new(c.max(1)).unwrap_or(NonZeroU16::MIN);
                p.screen_mut().set_size(nz_r, nz_c);
            }
            sess.rows = r;
            sess.cols = c;
            sess.dirty.store(true, Ordering::Release);
        }
    }

    /// Writes raw keystroke / UTF-8 / escape bytes directly to the interactive PTY shell.
    pub fn write_input(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        if let Some(ref mut sess) = self.session {
            if self.scroll_offset_lines != 0 {
                self.scroll_offset_lines = 0;
                if let Ok(mut p) = sess.parser.lock() {
                    p.screen_mut().set_scrollback(0);
                }
            }
            let _ = sess.writer.write_all(bytes);
            let _ = sess.writer.flush();
            sess.dirty.store(true, Ordering::Release);
        }
    }

    /// Runs a command (e.g. from Maven Explorer) directly inside the live interactive shell.
    pub fn run_command_in_shell(&mut self, cmd: &str, cwd: &Path) {
        let trimmed = cmd.trim();
        if trimmed.is_empty() {
            return;
        }
        let target_dir = resolve_valid_cwd(cwd);
        let was_alive = self.is_alive();
        if !was_alive {
            self.restart_shell(&target_dir);
        }
        let needs_cd = was_alive
            && self
                .session
                .as_ref()
                .is_some_and(|s| s.cwd != target_dir);
        let line = if needs_cd {
            if let Some(ref mut s) = self.session {
                s.cwd = target_dir.clone();
            }
            self.current_cwd = target_dir.clone();
            format!("{} && {}\r", shell_escape_cd(&target_dir), trimmed)
        } else {
            format!("{trimmed}\r")
        };
        self.write_input(line.as_bytes());
    }

    /// Sends `Ctrl+C` (`ETX`, `0x03`) to the interactive shell foreground process.
    pub fn send_interrupt(&mut self) {
        self.write_input(b"\x03");
    }

    /// Clears scrollback and sends `Ctrl+L` so the shell redraws a clean prompt at the top.
    pub fn clear_output(&mut self) {
        self.scroll_offset_lines = 0;
        if let Some(ref mut sess) = self.session {
            if let Ok(mut p) = sess.parser.lock() {
                p.screen_mut().set_scrollback(0);
            }
            let _ = sess.writer.write_all(b"\x0c");
            let _ = sess.writer.flush();
            sess.dirty.store(true, Ordering::Release);
        }
    }

    /// Scrolls the terminal scrollback buffer (`delta < 0` scrolls up into history).
    pub fn scroll_lines(&mut self, delta: isize) {
        if delta == 0 {
            return;
        }
        let Some(ref sess) = self.session else {
            return;
        };
        let next = (self.scroll_offset_lines as isize - delta).clamp(0, SCROLLBACK_LINES as isize)
            as usize;
        if let Ok(mut p) = sess.parser.lock() {
            p.screen_mut().set_scrollback(next);
            self.scroll_offset_lines = p.screen().scrollback();
        }
        sess.dirty.store(true, Ordering::Release);
    }

    /// Returns `true` if new PTY output arrived since the last poll.
    pub fn poll_output(&mut self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|s| s.dirty.swap(false, Ordering::AcqRel))
    }

    /// Borrows the current `vt100::Screen` snapshot for zero-copy rendering.
    pub fn with_screen<R>(&self, f: impl FnOnce(&vt100::Screen) -> R) -> Option<R> {
        let sess = self.session.as_ref()?;
        let guard = sess.parser.lock().ok()?;
        Some(f(guard.screen()))
    }

    /// Returns the currently visible terminal text (used for `Cmd+C` / `Ctrl+Shift+C` copy).
    pub fn visible_text(&self) -> String {
        self.with_screen(|s| s.contents()).unwrap_or_default()
    }

    pub fn application_cursor(&self) -> bool {
        self.with_screen(|s| s.application_cursor()).unwrap_or(false)
    }

    pub fn bracketed_paste(&self) -> bool {
        self.with_screen(|s| s.bracketed_paste()).unwrap_or(false)
    }

    /// Spawns the OS-appropriate native GUI terminal window directly at `cwd`!
    pub fn launch_native_os_terminal(&mut self, cwd: &Path) -> Result<String, String> {
        let target_dir = resolve_valid_cwd(cwd);

        let mut cmd = match &self.env.program {
            NativeTerminalProgram::LinuxArg {
                bin,
                dir_flag,
                equals_style,
            } => {
                let mut c = Command::new(bin);
                if *equals_style {
                    c.arg(format!("{dir_flag}={}", target_dir.display()));
                } else {
                    c.arg(dir_flag).arg(&target_dir);
                }
                c
            }
            NativeTerminalProgram::LinuxWezterm(bin) => {
                let mut c = Command::new(bin);
                c.arg("start").arg("--cwd").arg(&target_dir);
                c
            }
            NativeTerminalProgram::LinuxPlain(bin) => Command::new(bin),
            NativeTerminalProgram::MacApp(app) => {
                let mut c = Command::new("open");
                c.arg("-a").arg(app).arg(&target_dir);
                c
            }
            NativeTerminalProgram::WindowsTerminal(bin) => {
                let mut c = Command::new(bin);
                c.arg("-d").arg(&target_dir);
                c
            }
            NativeTerminalProgram::WindowsShell(shell_bin) => {
                let mut c = Command::new("cmd");
                c.args(["/C", "start", "", "/D"])
                    .arg(&target_dir)
                    .arg(shell_bin);
                if shell_bin.to_ascii_lowercase().contains("powershell")
                    || shell_bin.to_ascii_lowercase().contains("pwsh")
                {
                    c.arg("-NoExit");
                }
                c
            }
        };

        cmd.current_dir(&target_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        cmd.spawn().map_err(|e| {
            format!(
                "启动本地终端 {} 失败: {e}",
                self.env.native_terminal_label
            )
        })?;

        Ok(format!(
            "已启动 {} ({}) — 目录: {}",
            self.env.native_terminal_label,
            self.env.os_label,
            target_dir.display()
        ))
    }
}
