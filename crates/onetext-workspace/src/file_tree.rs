use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};

use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use rustc_hash::FxHashSet;

const MAX_RECENT_PROJECTS: usize = 24;

/// A mounted top-level project directory in the workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectRoot {
    pub path: PathBuf,
    pub name: String,
}

impl ProjectRoot {
    pub fn from_dir(path: PathBuf) -> Self {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| path.to_str().unwrap_or("Project"))
            .to_string();
        Self { path, name }
    }
}

/// Flattened visible row in the Multi-Project Explorer sidebar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlatTreeEntry {
    pub project_root: PathBuf,
    pub path: PathBuf,
    pub name: String,
    pub depth: u16,
    pub is_dir: bool,
    pub is_project_root: bool,
    pub expanded: bool,
}

/// Multi-Project Folder & File Explorer manager with `notify` filesystem watching,
/// project history tracking, and full file/folder CRUD.
pub struct FileTree {
    projects: Vec<ProjectRoot>,
    recent_projects: Vec<PathBuf>,
    expanded_dirs: FxHashSet<PathBuf>,
    entries: Vec<FlatTreeEntry>,
    pub selected_path: Option<PathBuf>,
    pub show_ignored_dirs: bool,
    pub scroll_y_px: f32,

    /// `(project_root, project_name, file_path)` tuples across all mounted projects for `Ctrl+P`.
    all_workspace_files: Vec<(PathBuf, String, PathBuf)>,
    files_index_dirty: bool,

    watcher: Option<RecommendedWatcher>,
    watch_rx: Option<Receiver<()>>,
}

impl Default for FileTree {
    fn default() -> Self {
        Self::new(None)
    }
}

impl FileTree {
    pub fn new(initial_project: Option<PathBuf>) -> Self {
        let mut tree = Self {
            projects: Vec::new(),
            recent_projects: Vec::new(),
            expanded_dirs: FxHashSet::default(),
            entries: Vec::new(),
            selected_path: None,
            show_ignored_dirs: false,
            scroll_y_px: 0.0,
            all_workspace_files: Vec::new(),
            files_index_dirty: true,
            watcher: None,
            watch_rx: None,
        };
        tree.init_watcher();
        if let Some(r) = initial_project {
            let _ = tree.add_project(r);
        }
        tree
    }

    /// Resolves a project root from a CLI argument, or from `cwd` when `cwd` is inside a project
    /// (avoiding mounting the user's entire `$HOME` directory when launched from a desktop icon).
    pub fn resolve_initial_root(cli_target: Option<&Path>) -> Option<PathBuf> {
        if let Some(target) = cli_target {
            let abs = fs::canonicalize(target).unwrap_or_else(|_| {
                std::env::current_dir()
                    .map(|cwd| cwd.join(target))
                    .unwrap_or_else(|_| target.to_path_buf())
            });
            if abs.is_dir() {
                return Some(abs);
            }
            let parent = abs.parent()?;
            let mut cur = Some(parent);
            while let Some(dir) = cur {
                if is_project_marker_dir(dir) {
                    return Some(dir.to_path_buf());
                }
                cur = dir.parent();
            }
            return Some(parent.to_path_buf());
        }

        let cwd = std::env::current_dir().ok()?;
        // Step up out of `target/release` or `target/debug` if binary was double-clicked in file manager
        if matches!(
            cwd.file_name().and_then(|n| n.to_str()),
            Some("release" | "debug")
        ) && cwd
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            == Some("target")
            && let Some(ws_root) = cwd.parent().and_then(Path::parent)
            && ws_root.join("Cargo.toml").exists()
        {
            return Some(ws_root.to_path_buf());
        }

        // When launched via Desktop App Icon, OS sets `cwd = $HOME` or `/`.
        // Don't auto-mount bare `$HOME` or `/` as a coding project unless it explicitly has a project marker!
        let home_dir = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from);
        let is_win_sys = cwd
            .to_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("C:\\Windows\\System32"));
        if (home_dir.as_deref() == Some(cwd.as_path()) || cwd.parent().is_none() || is_win_sys)
            && !is_project_marker_dir(&cwd)
        {
            return None;
        }

        Some(cwd)
    }

    fn init_watcher(&mut self) {
        let (tx, rx) = mpsc::channel::<()>();
        if let Ok(watcher) =
            notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
                if let Ok(ev) = res
                    && matches!(
                        ev.kind,
                        notify::EventKind::Create(_)
                            | notify::EventKind::Remove(_)
                            | notify::EventKind::Modify(notify::event::ModifyKind::Name(_))
                    )
                {
                    let _ = tx.send(());
                }
            })
        {
            self.watcher = Some(watcher);
            self.watch_rx = Some(rx);
        }
    }

    fn watch_dir(&mut self, dir: &Path) {
        if let Some(ref mut w) = self.watcher {
            let _ = w.watch(dir, RecursiveMode::NonRecursive);
        }
    }

    #[inline]
    pub fn projects(&self) -> &[ProjectRoot] {
        &self.projects
    }

    #[inline]
    pub fn recent_projects(&self) -> &[PathBuf] {
        &self.recent_projects
    }

    /// Primary / active project root (whichever project owns `selected_path`, or the first mounted project).
    pub fn active_project_root(&self) -> Option<&Path> {
        if let Some(ref sel) = self.selected_path
            && let Some(proj) = self.projects.iter().find(|p| sel.starts_with(&p.path))
        {
            return Some(&proj.path);
        }
        self.projects.first().map(|p| p.path.as_path())
    }

    /// Backwards-compatible alias for single-root callers.
    #[inline]
    pub fn root(&self) -> Option<&Path> {
        self.active_project_root()
    }

    pub fn workspace_display_name(&self) -> String {
        match self.projects.len() {
            0 => "未打开项目".to_string(),
            1 => self.projects[0].name.clone(),
            n => format!("{} 等 {} 个项目", self.projects[0].name, n),
        }
    }

    /// Mounts a project directory into the multi-project tree (keeping existing mounted projects!)
    /// and records it at the top of `recent_projects`.
    pub fn add_project(&mut self, dir: PathBuf) -> Option<PathBuf> {
        let canonical = fs::canonicalize(&dir).unwrap_or(dir);
        if !canonical.is_dir() {
            return None;
        }

        self.push_recent_project(canonical.clone());

        if !self.projects.iter().any(|p| p.path == canonical) {
            self.projects.push(ProjectRoot::from_dir(canonical.clone()));
            self.watch_dir(&canonical);
            self.files_index_dirty = true;
        }

        self.expanded_dirs.insert(canonical.clone());
        self.selected_path = Some(canonical.clone());
        self.refresh();
        Some(canonical)
    }

    /// Replaces all mounted projects with a single root (used only by explicit single-root tests).
    pub fn set_root(&mut self, root_dir: PathBuf) {
        self.projects.clear();
        self.expanded_dirs.clear();
        self.files_index_dirty = true;
        let _ = self.add_project(root_dir);
    }

    /// Removes (detaches) a mounted project from the active sidebar WITHOUT deleting any files on disk.
    /// The project remains in `recent_projects` for 1-click re-opening!
    pub fn remove_project(&mut self, project_path: &Path) -> bool {
        let before = self.projects.len();
        self.projects.retain(|p| p.path != project_path);
        if self.projects.len() == before {
            return false;
        }
        if let Some(ref mut w) = self.watcher {
            let _ = w.unwatch(project_path);
        }
        self.expanded_dirs.retain(|d| !d.starts_with(project_path));
        if self
            .selected_path
            .as_ref()
            .is_some_and(|s| s.starts_with(project_path))
        {
            self.selected_path = self.projects.first().map(|p| p.path.clone());
        }
        self.files_index_dirty = true;
        self.refresh();
        true
    }

    pub fn forget_recent_project(&mut self, path: &Path) {
        self.recent_projects.retain(|p| p != path);
    }

    fn push_recent_project(&mut self, canonical: PathBuf) {
        self.recent_projects.retain(|p| p != &canonical);
        self.recent_projects.insert(0, canonical);
        if self.recent_projects.len() > MAX_RECENT_PROJECTS {
            self.recent_projects.truncate(MAX_RECENT_PROJECTS);
        }
    }

    /// Restores full multi-project state from persistent disk cache (`workspace_state_v2.json`).
    pub fn restore_cached_state(
        &mut self,
        projects: Vec<PathBuf>,
        recent_projects: Vec<PathBuf>,
        expanded_dirs: Vec<PathBuf>,
        selected_path: Option<PathBuf>,
    ) {
        self.projects.clear();
        self.expanded_dirs.clear();

        for rp in recent_projects {
            if rp.is_dir() && !self.recent_projects.contains(&rp) {
                self.recent_projects.push(rp);
            }
        }
        if self.recent_projects.len() > MAX_RECENT_PROJECTS {
            self.recent_projects.truncate(MAX_RECENT_PROJECTS);
        }

        for dir in projects {
            let canonical = fs::canonicalize(&dir).unwrap_or(dir);
            if canonical.is_dir() && !self.projects.iter().any(|p| p.path == canonical) {
                self.watch_dir(&canonical);
                if !self.recent_projects.contains(&canonical) {
                    self.recent_projects.push(canonical.clone());
                }
                self.projects.push(ProjectRoot::from_dir(canonical));
            }
        }

        if expanded_dirs.is_empty() {
            for p in &self.projects {
                self.expanded_dirs.insert(p.path.clone());
            }
        } else {
            for ed in expanded_dirs {
                if ed.is_dir() {
                    self.watch_dir(&ed);
                    self.expanded_dirs.insert(ed);
                }
            }
        }

        self.selected_path = selected_path
            .filter(|p| p.exists())
            .or_else(|| self.projects.first().map(|p| p.path.clone()));
        self.files_index_dirty = true;
        self.refresh();
    }

    pub fn expanded_dirs_list(&self) -> Vec<PathBuf> {
        self.expanded_dirs.iter().cloned().collect()
    }

    /// Lists immediate subdirectories of `dir` (sorted alphabetically) for the in-app Folder Browser modal.
    pub fn list_subdirs(dir: &Path) -> Vec<PathBuf> {
        let Ok(rd) = fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut dirs: Vec<PathBuf> = rd
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
                let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if is_dir && !name.starts_with('.') {
                    Some(p)
                } else {
                    None
                }
            })
            .collect();
        dirs.sort_by_key(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_ascii_lowercase()
        });
        dirs
    }

    pub fn poll_fs_changes(&mut self) -> bool {
        let mut changed = false;
        if let Some(ref rx) = self.watch_rx {
            while rx.try_recv().is_ok() {
                changed = true;
            }
        }
        if changed {
            self.files_index_dirty = true;
            self.refresh();
        }
        changed
    }

    #[inline]
    pub fn entries(&self) -> &[FlatTreeEntry] {
        &self.entries
    }

    /// Rebuilds flattened visible rows across all mounted `projects`.
    pub fn refresh(&mut self) {
        self.entries.clear();
        let projects_snapshot = self.projects.clone();
        for proj in projects_snapshot {
            let expanded = self.expanded_dirs.contains(&proj.path);
            self.entries.push(FlatTreeEntry {
                project_root: proj.path.clone(),
                path: proj.path.clone(),
                name: proj.name,
                depth: 0,
                is_dir: true,
                is_project_root: true,
                expanded,
            });
            if expanded {
                self.walk_visible_dir(&proj.path, &proj.path, 1);
            }
        }
    }

    fn walk_visible_dir(&mut self, project_root: &Path, dir: &Path, depth: u16) {
        let Ok(read_dir) = fs::read_dir(dir) else {
            return;
        };
        let mut children: Vec<(bool, String, PathBuf)> = Vec::new();
        for item in read_dir.flatten() {
            let path = item.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()).map(String::from) else {
                continue;
            };
            if name == ".DS_Store" {
                continue;
            }
            let is_dir = item.file_type().map(|ft| ft.is_dir()).unwrap_or(false);
            if is_dir
                && !self.show_ignored_dirs
                && matches!(name.as_str(), ".git" | "target" | "node_modules" | ".idea")
            {
                continue;
            }
            children.push((is_dir, name, path));
        }

        children.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase()))
                .then_with(|| a.1.cmp(&b.1))
        });

        for (is_dir, name, path) in children {
            let expanded = is_dir && self.expanded_dirs.contains(&path);
            self.entries.push(FlatTreeEntry {
                project_root: project_root.to_path_buf(),
                path: path.clone(),
                name,
                depth,
                is_dir,
                is_project_root: false,
                expanded,
            });
            if expanded && depth < 16 {
                self.walk_visible_dir(project_root, &path, depth + 1);
            }
        }
    }

    pub fn toggle_dir(&mut self, dir: &Path) -> bool {
        let now_expanded = if self.expanded_dirs.contains(dir) {
            self.expanded_dirs.remove(dir);
            false
        } else {
            self.expanded_dirs.insert(dir.to_path_buf());
            self.watch_dir(dir);
            true
        };
        self.selected_path = Some(dir.to_path_buf());
        self.refresh();
        now_expanded
    }

    /// Refreshes the visible tree & invalidates the fuzzy-finder index after an external write/save-as.
    pub fn notify_external_write(&mut self, target: &Path) {
        self.files_index_dirty = true;
        self.refresh();
        self.reveal_path(target);
    }

    /// Expands ancestor folders inside whichever mounted project contains `target`.
    pub fn reveal_path(&mut self, target: &Path) {
        let canonical = fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
        let matching_root = self
            .projects
            .iter()
            .find(|p| canonical.starts_with(&p.path))
            .map(|p| p.path.clone());

        if let Some(root) = matching_root {
            self.expanded_dirs.insert(root.clone());
            let mut cur = canonical.parent();
            while let Some(dir) = cur {
                self.expanded_dirs.insert(dir.to_path_buf());
                if dir == root {
                    break;
                }
                cur = dir.parent();
            }
            self.selected_path = Some(canonical);
            self.refresh();
        }
    }

    /// Determines the directory where `+文件` / `+目录` should create new items.
    pub fn active_target_dir(&self) -> Option<PathBuf> {
        if let Some(ref sel) = self.selected_path {
            if sel.is_dir() {
                return Some(sel.clone());
            }
            if let Some(parent) = sel.parent() {
                return Some(parent.to_path_buf());
            }
        }
        self.projects.first().map(|p| p.path.clone())
    }

    pub fn is_mounted_project_root(&self, path: &Path) -> bool {
        self.projects.iter().any(|p| p.path == path)
    }

    pub fn create_file(&mut self, base_dir: &Path, relative_name: &str) -> io::Result<PathBuf> {
        let clean = relative_name.trim().trim_start_matches(['/', '\\']);
        if clean.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "文件名不能为空",
            ));
        }
        let target = base_dir.join(clean);
        if target.exists() {
            return Ok(target);
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::File::create(&target)?;
        self.files_index_dirty = true;
        self.reveal_path(&target);
        Ok(target)
    }

    pub fn create_folder(&mut self, base_dir: &Path, relative_name: &str) -> io::Result<PathBuf> {
        let clean = relative_name.trim().trim_start_matches(['/', '\\']);
        if clean.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "目录名不能为空",
            ));
        }
        let target = base_dir.join(clean);
        fs::create_dir_all(&target)?;
        self.expanded_dirs.insert(base_dir.to_path_buf());
        self.expanded_dirs.insert(target.clone());
        self.selected_path = Some(target.clone());
        self.files_index_dirty = true;
        self.refresh();
        Ok(target)
    }

    pub fn rename_entry(&mut self, old_path: &Path, new_name: &str) -> io::Result<PathBuf> {
        if self.is_mounted_project_root(old_path) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "不能直接重命名项目根目录",
            ));
        }
        let clean = new_name.trim();
        if clean.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "新名称不能为空",
            ));
        }
        let parent = old_path.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "无法重命名根路径")
        })?;
        let new_path = parent.join(clean);
        fs::rename(old_path, &new_path)?;
        if self.expanded_dirs.remove(old_path) {
            self.expanded_dirs.insert(new_path.clone());
        }
        self.selected_path = Some(new_path.clone());
        self.files_index_dirty = true;
        self.refresh();
        Ok(new_path)
    }

    pub fn delete_entry(&mut self, target: &Path) -> io::Result<()> {
        if self.is_mounted_project_root(target) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "不能删除项目根目录，请点击项目右侧 × 将其从工作台移除",
            ));
        }
        if target.is_dir() {
            fs::remove_dir_all(target)?;
        } else if target.exists() {
            fs::remove_file(target)?;
        }
        self.expanded_dirs.retain(|d| !d.starts_with(target));
        if self
            .selected_path
            .as_ref()
            .is_some_and(|s| s.starts_with(target))
        {
            self.selected_path = target.parent().map(Path::to_path_buf);
        }
        self.files_index_dirty = true;
        self.refresh();
        Ok(())
    }

    /// Returns `(project_root, project_name, file_path)` entries across ALL mounted projects (`Ctrl+P`).
    pub fn multi_project_files(&mut self) -> &[(PathBuf, String, PathBuf)] {
        if self.files_index_dirty {
            self.all_workspace_files.clear();
            let per_project_budget = (24_000 / self.projects.len().max(1)).max(2_000);
            for proj in &self.projects {
                let mut local = Vec::new();
                collect_all_files_bounded(&proj.path, &mut local, per_project_budget);
                for f in local {
                    self.all_workspace_files
                        .push((proj.path.clone(), proj.name.clone(), f));
                }
            }
            self.files_index_dirty = false;
        }
        &self.all_workspace_files
    }
}

fn is_project_marker_dir(dir: &Path) -> bool {
    dir.join(".git").exists()
        || dir.join("Cargo.toml").exists()
        || dir.join("package.json").exists()
        || dir.join("pyproject.toml").exists()
        || dir.join("go.mod").exists()
}

fn collect_all_files_bounded(dir: &Path, out: &mut Vec<PathBuf>, limit: usize) {
    if out.len() >= limit {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut subdirs = Vec::new();
    for entry in rd.flatten() {
        if out.len() >= limit {
            break;
        }
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if is_dir {
            if !matches!(
                name,
                ".git" | "target" | "node_modules" | ".idea" | "dist" | "build"
            ) {
                subdirs.push(path);
            }
        } else if name != ".DS_Store" {
            out.push(path);
        }
    }
    subdirs.sort();
    for sub in subdirs {
        collect_all_files_bounded(&sub, out, limit);
    }
}
