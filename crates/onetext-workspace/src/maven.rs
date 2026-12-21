//! VS Code-style Maven Explorer (`pom.xml` parser, multi-module discovery, cached tree state,
//! lifecycle/plugin/dependency/profile inspection, and safe command builder).

use std::fs;
use std::path::{Path, PathBuf};

use rustc_hash::FxHashSet;

use crate::file_tree::ProjectRoot;

/// Full Maven Default + Clean + Site lifecycle phases exposed in the VS Code-style Explorer.
pub const MAVEN_LIFECYCLE_GOALS: [&str; 9] = [
    "clean", "validate", "compile", "test", "package", "verify", "install", "site", "deploy",
];

/// Parsed `<dependency>` entry from a `pom.xml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MavenDependency {
    pub group_id: String,
    pub artifact_id: String,
    pub version: String,
    pub scope: String,
}

/// Parsed `<plugin>` entry from `<build><plugins>` (with resolved goals).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MavenPluginEntry {
    pub artifact_id: String,
    pub prefix: String,
    pub goals: Vec<String>,
}

/// Parsed Maven project node (`pom.xml`) forming a recursive parent→module tree.
#[derive(Clone, Debug)]
pub struct MavenProjectNode {
    pub artifact_id: String,
    pub group_id: String,
    pub version: String,
    pub packaging: String,
    pub dir: PathBuf,
    pub pom_path: PathBuf,
    pub dependencies: Vec<MavenDependency>,
    pub plugins: Vec<MavenPluginEntry>,
    pub profiles: Vec<String>,
    pub modules: Vec<MavenProjectNode>,
}

/// Discovered Maven module (`pom.xml`) inside mounted workspace projects (compatibility helper).
#[derive(Clone, Debug)]
pub struct MavenProjectModule {
    pub display_name: String,
    pub dir: PathBuf,
}

/// Cached Maven Explorer runtime state on [`crate::Workspace`].
/// Eliminates per-frame filesystem `pom.xml` scanning at 120 FPS.
#[derive(Clone, Debug)]
pub struct MavenExplorerState {
    pub projects: Vec<MavenProjectNode>,
    pub expanded_nodes: FxHashSet<String>,
    pub skip_tests: bool,
    pub offline: bool,
    pub active_profiles: FxHashSet<String>,
    pub initialized: bool,
    seen_roots: FxHashSet<PathBuf>,
}

impl Default for MavenExplorerState {
    fn default() -> Self {
        Self::new()
    }
}

impl MavenExplorerState {
    pub fn new() -> Self {
        Self {
            projects: Vec::new(),
            expanded_nodes: FxHashSet::default(),
            skip_tests: false,
            offline: false,
            active_profiles: FxHashSet::default(),
            initialized: false,
            seen_roots: FxHashSet::default(),
        }
    }

    /// Re-scans mounted workspace project roots for `pom.xml` files and updates the cached tree.
    pub fn refresh(&mut self, roots: &[ProjectRoot]) {
        self.projects = discover_maven_projects(roots);
        self.initialized = true;
        for proj in &self.projects {
            if self.seen_roots.insert(proj.pom_path.clone()) {
                let p = proj.pom_path.display();
                self.expanded_nodes.insert(format!("proj:{p}"));
                self.expanded_nodes.insert(format!("life:{p}"));
            }
        }
    }

    #[inline]
    pub fn is_expanded(&self, key: &str) -> bool {
        self.expanded_nodes.contains(key)
    }

    pub fn toggle_node(&mut self, key: &str) {
        if !self.expanded_nodes.remove(key) {
            self.expanded_nodes.insert(key.to_string());
        }
    }

    pub fn toggle_profile(&mut self, id: &str) {
        if !self.active_profiles.remove(id) {
            self.active_profiles.insert(id.to_string());
        }
    }

    /// Builds a safe Maven CLI command and working directory, preferring the nearest `mvnw` / `mvnw.cmd`
    /// wrapper (in `module_dir` or up to 4 ancestor directories) and appending active `-DskipTests`, `-o`,
    /// and `-P...` flags.
    pub fn build_command(&self, pom_path: &Path, module_dir: &Path, goal: &str) -> (String, PathBuf) {
        let safe_goal = sanitize_maven_goal(goal);
        let is_version_check = safe_goal == "-v" || safe_goal == "--version";
        let (base_cmd, work_dir) = resolve_wrapper_and_cwd(pom_path, module_dir);
        let mut parts = vec![base_cmd, safe_goal.clone()];

        if !is_version_check {
            if self.skip_tests
                && !matches!(
                    safe_goal.as_str(),
                    "clean" | "dependency:tree" | "help:effective-pom"
                )
            {
                parts.push("-DskipTests".to_string());
            }
            if self.offline {
                parts.push("-o".to_string());
            }
            if !self.active_profiles.is_empty() {
                let mut profs: Vec<&str> = self
                    .active_profiles
                    .iter()
                    .map(String::as_str)
                    .filter(|s| {
                        !s.is_empty()
                            && s.chars()
                                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                    })
                    .collect();
                profs.sort_unstable();
                if !profs.is_empty() {
                    parts.push(format!("-P{}", profs.join(",")));
                }
            }
        }

        (parts.join(" "), work_dir)
    }
}

fn sanitize_maven_goal(goal: &str) -> String {
    let trimmed = goal.trim();
    if trimmed == "-v" || trimmed == "--version" {
        return trimmed.to_string();
    }
    let filtered: String = trimmed
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
        .collect();
    if filtered.is_empty() {
        "compile".to_string()
    } else {
        filtered
    }
}

fn shell_quote_path_arg(p: &Path) -> String {
    let s = p.to_string_lossy();
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '\\' | '.' | '_' | '-' | ':'))
    {
        s.into_owned()
    } else {
        #[cfg(target_os = "windows")]
        {
            format!("\"{}\"", s.replace('"', ""))
        }
        #[cfg(not(target_os = "windows"))]
        {
            format!("'{}'", s.replace('\'', "'\\''"))
        }
    }
}

fn resolve_wrapper_and_cwd(pom_path: &Path, module_dir: &Path) -> (String, PathBuf) {
    #[cfg(target_os = "windows")]
    let (wrapper_name, local_cmd) = ("mvnw.cmd", ".\\mvnw.cmd");
    #[cfg(not(target_os = "windows"))]
    let (wrapper_name, local_cmd) = ("mvnw", "./mvnw");

    if module_dir.join(wrapper_name).is_file() {
        return (local_cmd.to_string(), module_dir.to_path_buf());
    }

    let mut cur = module_dir.parent();
    for _ in 0..4 {
        let Some(ancestor) = cur else {
            break;
        };
        if ancestor.join(wrapper_name).is_file() {
            let rel_pom = pom_path.strip_prefix(ancestor).unwrap_or(pom_path);
            let cmd = format!("{local_cmd} -f {}", shell_quote_path_arg(rel_pom));
            return (cmd, ancestor.to_path_buf());
        }
        cur = ancestor.parent();
    }

    ("mvn".to_string(), module_dir.to_path_buf())
}

/// Builds a safe Maven CLI command for `goal`, preferring project-local `mvnw` / `mvnw.cmd` Wrapper when present.
pub fn resolve_maven_invocation(dir: &Path, goal: &str) -> String {
    let final_goal = sanitize_maven_goal(goal);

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
            return format!("../mvnw {final_goal}");
        }
    }
    format!("mvn {final_goal}")
}

/// Flattens discovered Maven projects for callers that only need `(display_name, dir)`.
pub fn discover_maven_modules(projects: &[ProjectRoot]) -> Vec<MavenProjectModule> {
    let mut out = Vec::new();
    fn collect(nodes: &[MavenProjectNode], out: &mut Vec<MavenProjectModule>) {
        for n in nodes {
            out.push(MavenProjectModule {
                display_name: n.artifact_id.clone(),
                dir: n.dir.clone(),
            });
            collect(&n.modules, out);
        }
    }
    let tree = discover_maven_projects(projects);
    collect(&tree, &mut out);
    out
}

/// Recursively discovers Maven projects across mounted workspace roots and builds parent→module trees.
pub fn discover_maven_projects(roots: &[ProjectRoot]) -> Vec<MavenProjectNode> {
    let mut pom_paths = Vec::new();
    let mut seen_canon = FxHashSet::default();
    for root in roots {
        scan_poms_recursive(&root.path, 0, 4, &mut seen_canon, &mut pom_paths);
    }
    pom_paths.sort();

    // Parse every discovered pom once into a map keyed by canonical directory
    let mut child_dirs_claimed: FxHashSet<PathBuf> = FxHashSet::default();
    let mut raw_nodes: Vec<(PathBuf, MavenProjectNode, Vec<PathBuf>)> = Vec::new();
    for pom_path in pom_paths {
        let Some(dir) = pom_path.parent().map(Path::to_path_buf) else {
            continue;
        };
        let canon_dir = fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        let (node, declared_modules) = parse_pom_xml(&pom_path, &dir);
        let mut child_canon_list = Vec::new();
        for mod_rel in declared_modules {
            let mod_dir = dir.join(mod_rel.trim());
            let mod_pom = mod_dir.join("pom.xml");
            if mod_pom.is_file() {
                let mc = fs::canonicalize(&mod_dir).unwrap_or(mod_dir);
                if mc != canon_dir {
                    child_dirs_claimed.insert(mc.clone());
                    child_canon_list.push(mc);
                }
            }
        }
        raw_nodes.push((canon_dir, node, child_canon_list));
    }

    // Build lookup by canonical dir to assemble recursive module trees
    let mut node_map: std::collections::HashMap<PathBuf, MavenProjectNode> = raw_nodes
        .iter()
        .map(|(k, n, _)| (k.clone(), n.clone()))
        .collect();
    let children_map: std::collections::HashMap<PathBuf, Vec<PathBuf>> = raw_nodes
        .iter()
        .map(|(k, _, c)| (k.clone(), c.clone()))
        .collect();

    fn assemble(
        canon_dir: &Path,
        node_map: &mut std::collections::HashMap<PathBuf, MavenProjectNode>,
        children_map: &std::collections::HashMap<PathBuf, Vec<PathBuf>>,
        visiting: &mut FxHashSet<PathBuf>,
    ) -> Option<MavenProjectNode> {
        if !visiting.insert(canon_dir.to_path_buf()) {
            return None;
        }
        let mut node = node_map.remove(canon_dir)?;
        if let Some(child_dirs) = children_map.get(canon_dir) {
            for cd in child_dirs {
                if let Some(child_node) = assemble(cd, node_map, children_map, visiting) {
                    node.modules.push(child_node);
                }
            }
        }
        visiting.remove(canon_dir);
        Some(node)
    }

    let mut top_level = Vec::new();
    let mut visiting = FxHashSet::default();
    let ordered_keys: Vec<PathBuf> = raw_nodes.iter().map(|(k, _, _)| k.clone()).collect();
    for key in ordered_keys {
        if child_dirs_claimed.contains(&key) {
            continue;
        }
        if let Some(node) = assemble(&key, &mut node_map, &children_map, &mut visiting) {
            top_level.push(node);
        }
    }
    // Include any unclaimed cycle/orphan nodes defensively
    let leftover_keys: Vec<PathBuf> = node_map.keys().cloned().collect();
    for key in leftover_keys {
        if let Some(node) = assemble(&key, &mut node_map, &children_map, &mut visiting) {
            top_level.push(node);
        }
    }
    top_level
}

fn scan_poms_recursive(
    dir: &Path,
    depth: u8,
    max_depth: u8,
    seen_canon: &mut FxHashSet<PathBuf>,
    out: &mut Vec<PathBuf>,
) {
    let pom = dir.join("pom.xml");
    if pom.is_file() {
        let canon = fs::canonicalize(&pom).unwrap_or_else(|_| pom.clone());
        if seen_canon.insert(canon) {
            out.push(pom);
        }
    }
    if depth >= max_depth {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut subdirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_dir()
                && p.file_name().and_then(|n| n.to_str()).is_some_and(|name| {
                    !name.starts_with('.')
                        && !matches!(
                            name,
                            "target" | "node_modules" | "build" | "dist" | "out" | ".git"
                        )
                })
        })
        .collect();
    subdirs.sort();
    for sub in subdirs.into_iter().take(64) {
        scan_poms_recursive(&sub, depth + 1, max_depth, seen_canon, out);
    }
}

/// Parses a `pom.xml` file into a [`MavenProjectNode`] and its list of `<module>` relative paths.
pub fn parse_pom_xml(pom_path: &Path, dir: &Path) -> (MavenProjectNode, Vec<String>) {
    let fallback_name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("module")
        .to_string();
    let raw = fs::read_to_string(pom_path).unwrap_or_default();
    let clean = strip_xml_comments(&raw);

    let parent_block = extract_first_block(&clean, "parent").unwrap_or("");
    let parent_group = extract_tag_value(parent_block, "groupId").unwrap_or_default();
    let parent_version = extract_tag_value(parent_block, "version").unwrap_or_default();

    // Strip nested container blocks before reading top-level project coordinates
    let top_level_xml = strip_blocks(
        &clean,
        &[
            "parent",
            "dependencies",
            "dependencyManagement",
            "build",
            "profiles",
            "reporting",
            "modules",
            "repositories",
            "pluginRepositories",
            "distributionManagement",
        ],
    );

    let artifact_id = extract_tag_value(&top_level_xml, "artifactId")
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_name);
    let group_id = extract_tag_value(&top_level_xml, "groupId")
        .filter(|s| !s.is_empty())
        .unwrap_or(parent_group);
    let version = extract_tag_value(&top_level_xml, "version")
        .filter(|s| !s.is_empty())
        .unwrap_or(parent_version);
    let packaging = extract_tag_value(&top_level_xml, "packaging")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "jar".to_string());

    // Dependencies (outside `<dependencyManagement>` and `<profiles>`)
    let deps_scope_xml = strip_blocks(&clean, &["dependencyManagement", "build", "profiles"]);
    let mut dependencies = Vec::new();
    for deps_block in extract_blocks(&deps_scope_xml, "dependencies") {
        for dep_xml in extract_blocks(deps_block, "dependency") {
            let Some(art) = extract_tag_value(dep_xml, "artifactId") else {
                continue;
            };
            let grp = extract_tag_value(dep_xml, "groupId").unwrap_or_default();
            let ver = extract_tag_value(dep_xml, "version").unwrap_or_default();
            let scope = extract_tag_value(dep_xml, "scope").unwrap_or_default();
            dependencies.push(MavenDependency {
                group_id: grp,
                artifact_id: art,
                version: ver,
                scope,
            });
        }
    }

    // Build Plugins (outside `<pluginManagement>`)
    let mut plugins: Vec<MavenPluginEntry> = Vec::new();
    let mut seen_plugins = FxHashSet::default();
    if let Some(build_xml) = extract_first_block(&clean, "build") {
        let direct_build = strip_blocks(build_xml, &["pluginManagement"]);
        for plugins_block in extract_blocks(&direct_build, "plugins") {
            for plugin_xml in extract_blocks(plugins_block, "plugin") {
                let Some(art) = extract_tag_value(plugin_xml, "artifactId") else {
                    continue;
                };
                if !seen_plugins.insert(art.clone()) {
                    continue;
                }
                let prefix = derive_plugin_prefix(&art);
                let mut goals = default_goals_for_plugin(&art);
                for goal_val in extract_all_tag_values(plugin_xml, "goal") {
                    let g = if goal_val.contains(':') {
                        goal_val
                    } else {
                        format!("{prefix}:{goal_val}")
                    };
                    if !goals.contains(&g) {
                        goals.push(g);
                    }
                }
                plugins.push(MavenPluginEntry {
                    artifact_id: art,
                    prefix,
                    goals,
                });
            }
        }
    }
    // Always offer standard diagnostic utility plugins like VS Code's Maven Explorer
    if !seen_plugins.contains("maven-dependency-plugin") {
        plugins.push(MavenPluginEntry {
            artifact_id: "maven-dependency-plugin".to_string(),
            prefix: "dependency".to_string(),
            goals: vec![
                "dependency:tree".to_string(),
                "dependency:analyze".to_string(),
                "dependency:resolve".to_string(),
            ],
        });
    }
    if !seen_plugins.contains("maven-help-plugin") {
        plugins.push(MavenPluginEntry {
            artifact_id: "maven-help-plugin".to_string(),
            prefix: "help".to_string(),
            goals: vec!["help:effective-pom".to_string()],
        });
    }

    // Profiles
    let mut profiles = Vec::new();
    for profs_block in extract_blocks(&clean, "profiles") {
        for prof_xml in extract_blocks(profs_block, "profile") {
            if let Some(id) = extract_tag_value(prof_xml, "id")
                && !profiles.contains(&id)
            {
                profiles.push(id);
            }
        }
    }

    // Modules
    let mut declared_modules = Vec::new();
    for mods_block in extract_blocks(&clean, "modules") {
        for m in extract_all_tag_values(mods_block, "module") {
            if !declared_modules.contains(&m) {
                declared_modules.push(m);
            }
        }
    }

    (
        MavenProjectNode {
            artifact_id,
            group_id,
            version,
            packaging,
            dir: dir.to_path_buf(),
            pom_path: pom_path.to_path_buf(),
            dependencies,
            plugins,
            profiles,
            modules: Vec::new(),
        },
        declared_modules,
    )
}

fn derive_plugin_prefix(artifact_id: &str) -> String {
    let s = artifact_id
        .strip_prefix("maven-")
        .unwrap_or(artifact_id);
    let s = s.strip_suffix("-maven-plugin").unwrap_or(s);
    let s = s.strip_suffix("-plugin").unwrap_or(s);
    s.to_string()
}

fn default_goals_for_plugin(artifact_id: &str) -> Vec<String> {
    match artifact_id {
        "spring-boot-maven-plugin" => vec![
            "spring-boot:run".into(),
            "spring-boot:repackage".into(),
            "spring-boot:build-image".into(),
        ],
        "maven-dependency-plugin" => vec![
            "dependency:tree".into(),
            "dependency:analyze".into(),
            "dependency:resolve".into(),
        ],
        "maven-surefire-plugin" => vec!["surefire:test".into()],
        "maven-compiler-plugin" => vec!["compiler:compile".into(), "compiler:testCompile".into()],
        "maven-jar-plugin" => vec!["jar:jar".into()],
        "maven-source-plugin" => vec!["source:jar".into()],
        "maven-javadoc-plugin" => vec!["javadoc:javadoc".into()],
        "maven-clean-plugin" => vec!["clean:clean".into()],
        "exec-maven-plugin" => vec!["exec:java".into()],
        "spotless-maven-plugin" => vec!["spotless:check".into(), "spotless:apply".into()],
        "formatter-maven-plugin" => vec!["formatter:format".into()],
        "maven-help-plugin" => vec!["help:effective-pom".into()],
        "maven-assembly-plugin" => vec!["assembly:single".into()],
        "maven-shade-plugin" => vec!["shade:shade".into()],
        "quarkus-maven-plugin" => vec!["quarkus:dev".into(), "quarkus:build".into()],
        _ => {
            let p = derive_plugin_prefix(artifact_id);
            vec![format!("{p}:help")]
        }
    }
}

fn strip_xml_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        if let Some(end) = rest[start + 4..].find("-->") {
            rest = &rest[start + 4 + end + 3..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn strip_blocks(input: &str, tags: &[&str]) -> String {
    let mut cur = input.to_string();
    for &tag in tags {
        let open = format!("<{tag}");
        let close = format!("</{tag}>");
        let mut next = String::with_capacity(cur.len());
        let mut pos = 0;
        while pos < cur.len() {
            let Some(rel) = cur[pos..].find(&open) else {
                next.push_str(&cur[pos..]);
                break;
            };
            let idx = pos + rel;
            let after_name = idx + open.len();
            let valid_delim = cur
                .as_bytes()
                .get(after_name)
                .is_some_and(|b| matches!(b, b'>' | b' ' | b'\t' | b'\n' | b'\r' | b'/'));
            if !valid_delim {
                next.push_str(&cur[pos..after_name]);
                pos = after_name;
                continue;
            }
            next.push_str(&cur[pos..idx]);
            if let Some(rel_end) = cur[after_name..].find(&close) {
                pos = after_name + rel_end + close.len();
            } else {
                pos = cur.len();
            }
        }
        cur = next;
    }
    cur
}

fn extract_blocks<'a>(input: &'a str, tag: &str) -> Vec<&'a str> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < input.len() {
        let Some(rel) = input[pos..].find(&open) else {
            break;
        };
        let idx = pos + rel;
        let after_name = idx + open.len();
        let valid_delim = input
            .as_bytes()
            .get(after_name)
            .is_some_and(|b| matches!(b, b'>' | b' ' | b'\t' | b'\n' | b'\r'));
        if !valid_delim {
            pos = after_name;
            continue;
        }
        let Some(gt_rel) = input[after_name..].find('>') else {
            break;
        };
        let body_start = after_name + gt_rel + 1;
        if input.as_bytes().get(body_start.saturating_sub(2)) == Some(&b'/') {
            pos = body_start;
            continue;
        }
        let Some(end_rel) = input[body_start..].find(&close) else {
            break;
        };
        let body_end = body_start + end_rel;
        out.push(&input[body_start..body_end]);
        pos = body_end + close.len();
    }
    out
}

fn extract_first_block<'a>(input: &'a str, tag: &str) -> Option<&'a str> {
    extract_blocks(input, tag).into_iter().next()
}

fn extract_tag_value(input: &str, tag: &str) -> Option<String> {
    extract_all_tag_values(input, tag).into_iter().next()
}

fn extract_all_tag_values(input: &str, tag: &str) -> Vec<String> {
    extract_blocks(input, tag)
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}
