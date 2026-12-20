//! Built-in Cross-Platform `Terminal` Plugin Host & `Maven` Project Lifecycle Helper.
//!
//! - Auto-detects host OS (`Linux` / distro, `Windows`, `macOS`), default shell, and native GUI terminal
//!   (`spinel-terminal`, `ptyxis`, `gnome-terminal`, `konsole`, `xfce4-terminal`, `alacritty`, `kitty`,
//!   `foot`, `xterm` on Linux; `Windows Terminal (wt.exe)`, `PowerShell`, `cmd.exe` on Windows;
//!   `iTerm.app` / `Terminal.app` on macOS).
//! - Launches the native OS terminal directly in the active project directory with one click.
//! - Also provides a non-blocking embedded command runner in the bottom `Terminal` dock (`Ctrl+J`).

use std::env;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver};

use crate::file_tree::ProjectRoot;

/// Standard Maven lifecycle goals exposed by the Left `Maven` plugin.
pub const MAVEN_LIFECYCLE_GOALS: [&str; 6] = [
    "clean", "validate", "compile", "test", "package", "install",
];

#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NativeTerminalProgram {
    LinuxArg { bin: String, dir_flag: &'static str, equals_style: bool },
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
        let distro = fs::read_to_string("/etc/os-release")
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

        // Check `$TERMINAL` override first, then probe popular Linux / SpinelOS GUI terminals in `$PATH`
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

/// Live runtime state for the built-in `Terminal` bottom dock plugin.
pub struct TerminalPluginHost {
    pub env: DetectedTerminalEnv,
    pub input_line: String,
    pub input_focused: bool,
    pub output_lines: Vec<String>,
    /// Lines scrolled up from the bottom of `output_lines` (`0` = pinned to latest output).
    pub scroll_offset_lines: usize,
    pub running: bool,
    active_pid: Arc<AtomicU32>,
    rx: Option<Receiver<TerminalMsg>>,
}

enum TerminalMsg {
    Line(String),
    Done(i32),
}

impl Default for TerminalPluginHost {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for TerminalPluginHost {
    fn drop(&mut self) {
        self.terminate_active_process_tree();
    }
}

impl TerminalPluginHost {
    pub fn new() -> Self {
        let env = DetectedTerminalEnv::detect();
        let welcome = format!(
            "[Terminal] 已识别系统: {}  |  Shell: {}  |  本地终端: {}",
            env.os_label, env.shell_label, env.native_terminal_label
        );
        Self {
            env,
            input_line: String::new(),
            input_focused: false,
            output_lines: vec![
                welcome,
                "提示: 点击右上角「打开本地系统终端」可拉起系统原生终端，或在下方输入命令按 Enter 直接执行。".into(),
            ],
            scroll_offset_lines: 0,
            running: false,
            active_pid: Arc::new(AtomicU32::new(0)),
            rx: None,
        }
    }

    pub fn clear_output(&mut self) {
        self.output_lines.clear();
        self.scroll_offset_lines = 0;
        self.push_line(format!(
            "[Terminal] {} · {}",
            self.env.os_label, self.env.native_terminal_label
        ));
    }

    fn terminate_active_process_tree(&self) -> bool {
        let pid = self.active_pid.swap(0, Ordering::SeqCst);
        if pid == 0 {
            return false;
        }
        #[cfg(unix)]
        {
            // Negative PID targets the entire process group created via `process_group(0)`
            let pgid = format!("-{pid}");
            let _ = Command::new("kill")
                .args(["-TERM", &pgid])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        #[cfg(windows)]
        {
            let _ = Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        true
    }

    /// Stops any currently running background command cleanly (`Ctrl+C` / `[停止]` button).
    pub fn stop_running_command(&mut self) {
        if self.terminate_active_process_tree() || self.running {
            self.running = false;
            self.rx = None;
            self.push_line("[已终止当前运行命令]".into());
            self.scroll_offset_lines = 0;
        }
    }

    fn push_line(&mut self, line: String) {
        const MAX_LINES: usize = 200;
        self.output_lines.push(line);
        if self.output_lines.len() > MAX_LINES {
            let drain_n = self.output_lines.len() - MAX_LINES;
            self.output_lines.drain(0..drain_n);
        }
    }

    /// Drains non-blocking background command output (`true` if new lines arrived).
    pub fn poll_output(&mut self) -> bool {
        let mut changed = false;
        let mut finished = false;
        let mut pending = Vec::new();
        if let Some(ref rx) = self.rx {
            while let Ok(msg) = rx.try_recv() {
                pending.push(msg);
            }
        }
        for msg in pending {
            changed = true;
            match msg {
                TerminalMsg::Line(l) => self.push_line(l),
                TerminalMsg::Done(code) => {
                    if code != 0 {
                        self.push_line(format!("[进程退出，状态码: {code}]"));
                    }
                    finished = true;
                }
            }
        }
        if finished {
            self.active_pid.store(0, Ordering::SeqCst);
            self.running = false;
            self.rx = None;
        }
        changed
    }

    /// Spawns the OS-appropriate native GUI terminal window directly at `cwd`!
    pub fn launch_native_os_terminal(&mut self, cwd: &Path) -> Result<String, String> {
        let target_dir = if cwd.is_dir() {
            cwd.to_path_buf()
        } else {
            env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
        };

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

        let msg = format!(
            "已启动 {} ({}) — 目录: {}",
            self.env.native_terminal_label,
            self.env.os_label,
            target_dir.display()
        );
        self.push_line(format!("$ [打开系统终端] {msg}"));
        Ok(msg)
    }

    /// Runs a shell command asynchronously inside `cwd` and streams stdout/stderr to the bottom Terminal panel.
    pub fn run_command_async(&mut self, raw_cmd: &str, cwd: &Path) {
        let trimmed = raw_cmd.trim();
        if trimmed.is_empty() {
            return;
        }
        // Prevent orphan background processes if a previous command was still running
        let _ = self.terminate_active_process_tree();
        self.scroll_offset_lines = 0;

        let target_dir = if cwd.is_dir() {
            cwd.to_path_buf()
        } else {
            env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
        };

        self.push_line(format!("{} $ {}", target_dir.display(), trimmed));
        let cmd_owned = trimmed.to_string();
        let shell_prog = self.env.shell_program.clone();
        let (tx, rx) = mpsc::channel();
        let pid_slot = Arc::new(AtomicU32::new(0));
        self.active_pid = Arc::clone(&pid_slot);
        self.running = true;
        self.rx = Some(rx);

        std::thread::spawn(move || {
            let mut command = {
                #[cfg(target_os = "windows")]
                {
                    let lower = shell_prog.to_ascii_lowercase();
                    if lower.contains("powershell") || lower.contains("pwsh") {
                        let mut c = Command::new(&shell_prog);
                        c.args(["-NoProfile", "-Command", &cmd_owned]);
                        c
                    } else {
                        let mut c = Command::new("cmd");
                        c.args(["/C", &cmd_owned]);
                        c
                    }
                }
                #[cfg(not(target_os = "windows"))]
                {
                    use std::os::unix::process::CommandExt;
                    let mut c = Command::new(&shell_prog);
                    c.args(["-c", &cmd_owned]);
                    c.process_group(0);
                    c
                }
            };

            command
                .current_dir(&target_dir)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());

            match command.spawn() {
                Ok(mut child) => {
                    pid_slot.store(child.id(), Ordering::SeqCst);
                    let err_join = child.stderr.take().map(|err_pipe| {
                        let tx_err = tx.clone();
                        std::thread::spawn(move || {
                            for line in BufReader::new(err_pipe).lines().map_while(Result::ok) {
                                let _ = tx_err.send(TerminalMsg::Line(line));
                            }
                        })
                    });
                    if let Some(out_pipe) = child.stdout.take() {
                        for line in BufReader::new(out_pipe).lines().map_while(Result::ok) {
                            let _ = tx.send(TerminalMsg::Line(line));
                        }
                    }
                    // Join stderr reader BEFORE sending Done so trailing compilation errors are never lost!
                    if let Some(handle) = err_join {
                        let _ = handle.join();
                    }
                    let code = child.wait().map(|s| s.code().unwrap_or(0)).unwrap_or(-1);
                    pid_slot.store(0, Ordering::SeqCst);
                    let _ = tx.send(TerminalMsg::Done(code));
                }
                Err(e) => {
                    pid_slot.store(0, Ordering::SeqCst);
                    let _ = tx.send(TerminalMsg::Line(format!("执行失败: {e}")));
                    let _ = tx.send(TerminalMsg::Done(-1));
                }
            }
        });
    }
}

/// Discovered Maven module (`pom.xml`) inside mounted workspace projects.
#[derive(Clone, Debug)]
pub struct MavenProjectModule {
    pub display_name: String,
    pub dir: PathBuf,
}

/// Scans mounted project roots (and immediate child directories) for `pom.xml`.
pub fn discover_maven_modules(projects: &[ProjectRoot]) -> Vec<MavenProjectModule> {
    let mut modules = Vec::new();
    for proj in projects {
        let root_pom = proj.path.join("pom.xml");
        if root_pom.is_file() {
            let artifact = extract_pom_artifact_id(&root_pom).unwrap_or_else(|| proj.name.clone());
            modules.push(MavenProjectModule {
                display_name: artifact,
                dir: proj.path.clone(),
            });
        }
        if let Ok(entries) = fs::read_dir(&proj.path) {
            let mut subdirs: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            subdirs.sort();
            for sub in subdirs.into_iter().take(24) {
                let sub_pom = sub.join("pom.xml");
                if sub_pom.is_file() {
                    let fallback = sub
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("module")
                        .to_string();
                    let artifact = extract_pom_artifact_id(&sub_pom).unwrap_or(fallback);
                    modules.push(MavenProjectModule {
                        display_name: artifact,
                        dir: sub,
                    });
                }
            }
        }
    }
    modules
}

fn extract_pom_artifact_id(pom_path: &Path) -> Option<String> {
    let raw = fs::read_to_string(pom_path).ok()?;
    // Skip `<parent>...</parent>` block if present so we pick the project's own `<artifactId>`
    let search_slice = if let Some(after_parent) = raw.split("</parent>").nth(1) {
        after_parent
    } else {
        raw.as_str()
    };
    let start = search_slice.find("<artifactId>")? + "<artifactId>".len();
    let end = search_slice[start..].find("</artifactId>")? + start;
    let id = search_slice[start..end].trim();
    (!id.is_empty()).then(|| id.to_string())
}

/// Builds a safe Maven CLI command for `goal`, preferring project-local `mvnw` / `mvnw.cmd` Wrapper when present.
pub fn resolve_maven_invocation(dir: &Path, goal: &str) -> String {
    let safe_goal: String = goal
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
        .collect();
    let final_goal = if safe_goal.is_empty() {
        "compile"
    } else {
        safe_goal.as_str()
    };

    #[cfg(target_os = "windows")]
    {
        if dir.join("mvnw.cmd").is_file() {
            return format!(".\\mvnw.cmd {final_goal}");
        }
        if dir.parent().is_some_and(|p| p.join("mvnw.cmd").is_file()) {
            return format!("..\\mvnw.cmd {final_goal}");
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        if dir.join("mvnw").is_file() {
            return format!("./mvnw {final_goal}");
        }
        if dir.parent().is_some_and(|p| p.join("mvnw").is_file()) {
            return format!(" ../mvnw {final_goal}").trim().to_string();
        }
    }
    format!("mvn {final_goal}")
}
