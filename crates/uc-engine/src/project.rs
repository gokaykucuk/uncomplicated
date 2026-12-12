//! Per-directory project context for JS/TS files (package.json dependencies, tsconfig options).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustc_hash::FxHashMap;
use uc_js::ProjectInfo;
use uc_js::project::{read_package_json, read_tsconfig};

/// Resolves the project context of every directory containing analyzed JS/TS files.
pub struct Projects {
    root: PathBuf,
    by_dir: FxHashMap<PathBuf, Arc<ProjectInfo>>,
    hashes: FxHashMap<usize, u64>,
}

impl Projects {
    pub fn new(root: &Path, files: impl Iterator<Item = PathBuf>) -> Self {
        let mut p = Projects { root: root.to_path_buf(), by_dir: FxHashMap::default(), hashes: FxHashMap::default() };
        let mut dirs: Vec<PathBuf> = files.filter_map(|f| f.parent().map(Path::to_path_buf)).collect();
        dirs.sort();
        dirs.dedup();
        for d in dirs {
            p.resolve(&d);
        }
        for info in p.by_dir.values() {
            let key = Arc::as_ptr(info) as usize;
            p.hashes.entry(key).or_insert_with(|| {
                let mut deps: Vec<_> = info.deps.iter().collect();
                deps.sort();
                let s = format!("{deps:?}{:?}", (&info.module_type, &info.engines_node, &info.ts_lib, &info.ts_target, &info.ts_module, &info.ts_base_url, &info.ts_paths, &info.package_names, &info.module_aliases, &info.workspaces));
                xxhash_rust::xxh3::xxh3_64(s.as_bytes())
            });
        }
        p
    }

    fn resolve(&mut self, dir: &Path) -> Arc<ProjectInfo> {
        if let Some(i) = self.by_dir.get(dir) {
            return i.clone();
        }
        let inherited = match dir.parent() {
            Some(parent) if dir != self.root && dir.starts_with(&self.root) => self.resolve(parent),
            _ => Arc::new(ProjectInfo::default()),
        };
        let pkg = dir.join("package.json");
        let ts = dir.join("tsconfig.json");
        let (has_pkg, has_ts) = (pkg.is_file(), ts.is_file());
        let info = if has_pkg || has_ts {
            let mut info = (*inherited).clone();
            info.has_package_json |= has_pkg;
            if has_pkg && let Some(p) = read_package_json(&pkg) {
                info.catalog.extend(p.catalog);
                // `catalog:` ranges refer to versions declared by a workspace root.
                let deps = p.deps.into_iter().map(|(k, v)| {
                    let resolved = if v.starts_with("catalog:") { info.catalog.get(&k).cloned() } else { None };
                    (k, resolved.unwrap_or(v))
                });
                info.deps.extend(deps);
                info.module_type = p.module_type;
                info.engines_node = p.engines_node;
                if let Some(n) = p.name {
                    info.package_names.insert(0, n);
                }
                info.module_aliases.extend(p.module_aliases);
                info.workspaces.extend(p.workspaces);
            }
            if has_ts && let Some(t) = read_tsconfig(&ts) {
                info.ts_lib = t.lib;
                info.ts_target = t.target;
                info.ts_module = t.module;
                info.ts_base_url = t.base_url;
                info.ts_paths = t.paths;
                info.tsconfig_dir = Some(dir.to_path_buf());
            }
            info.compute_es_years();
            Arc::new(info)
        } else {
            inherited
        };
        self.by_dir.insert(dir.to_path_buf(), info.clone());
        info
    }

    pub fn for_file(&self, file: &Path) -> Option<&ProjectInfo> {
        file.parent().and_then(|d| self.by_dir.get(d)).map(|a| &**a)
    }

    /// Hash of a file's project context (part of its cache key).
    pub fn hash_for(&self, file: &Path) -> u64 {
        file.parent()
            .and_then(|d| self.by_dir.get(d))
            .and_then(|a| self.hashes.get(&(Arc::as_ptr(a) as usize)).copied())
            .unwrap_or(0)
    }
}

/// Per-directory Go module context: the `go` directive of the nearest `go.mod`.
pub struct GoProjects {
    by_dir: FxHashMap<PathBuf, Option<(u32, u32)>>,
}

impl GoProjects {
    pub fn new(root: &Path, files: impl Iterator<Item = PathBuf>) -> Self {
        let mut p = GoProjects { by_dir: FxHashMap::default() };
        let mut dirs: Vec<PathBuf> = files.filter_map(|f| f.parent().map(Path::to_path_buf)).collect();
        dirs.sort();
        dirs.dedup();
        for d in dirs {
            p.resolve(root, &d);
        }
        p
    }

    fn resolve(&mut self, root: &Path, dir: &Path) -> Option<(u32, u32)> {
        if let Some(v) = self.by_dir.get(dir) {
            return *v;
        }
        let v = match std::fs::read_to_string(dir.join("go.mod")) {
            Ok(text) => parse_go_directive(&text),
            Err(_) => match dir.parent() {
                Some(parent) if dir != root && dir.starts_with(root) => self.resolve(root, parent),
                _ => None,
            },
        };
        self.by_dir.insert(dir.to_path_buf(), v);
        v
    }

    pub fn version_for(&self, file: &Path) -> Option<(u32, u32)> {
        file.parent().and_then(|d| self.by_dir.get(d).copied().flatten())
    }

    /// Hash of a file's module context (part of its cache key).
    pub fn hash_for(&self, file: &Path) -> u64 {
        self.version_for(file).map_or(0, |(a, b)| ((a as u64) << 32 | b as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15))
    }
}

/// A Rust crate: the directory of its `Cargo.toml` and what the manifest says about its files.
#[derive(Debug)]
pub struct RustCrate {
    pub root: PathBuf,
    pub info: uc_rust::ProjectInfo,
    hash: u64,
}

/// Per-directory Rust crate context: the nearest `Cargo.toml` (inside the analyzed root), its
/// edition and the Clippy lints its `[lints.clippy]` table allows, with `edition.workspace` and
/// `lints.workspace` inherited from the workspace manifest.
pub struct RustProjects {
    by_dir: FxHashMap<PathBuf, Option<std::sync::Arc<RustCrate>>>,
    no_project: uc_rust::ProjectInfo,
}

impl RustProjects {
    pub fn new(root: &Path, files: impl Iterator<Item = PathBuf>) -> Self {
        let mut p = RustProjects { by_dir: FxHashMap::default(), no_project: uc_rust::ProjectInfo::default() };
        let mut dirs: Vec<PathBuf> = files.filter_map(|f| f.parent().map(Path::to_path_buf)).collect();
        dirs.sort();
        dirs.dedup();
        for d in dirs {
            p.resolve(root, &d);
        }
        p
    }

    fn resolve(&mut self, root: &Path, dir: &Path) -> Option<std::sync::Arc<RustCrate>> {
        if let Some(v) = self.by_dir.get(dir) {
            return v.clone();
        }
        let v = match std::fs::read_to_string(dir.join("Cargo.toml")) {
            Ok(text) => Some(std::sync::Arc::new(rust_crate(root, dir, &text))),
            Err(_) => match dir.parent() {
                Some(parent) if dir != root && dir.starts_with(root) => self.resolve(root, parent),
                _ => None,
            },
        };
        self.by_dir.insert(dir.to_path_buf(), v.clone());
        v
    }

    /// The crate a file belongs to.
    pub fn crate_for(&self, file: &Path) -> Option<&RustCrate> {
        file.parent().and_then(|d| self.by_dir.get(d)).and_then(|c| c.as_deref())
    }

    pub fn info_for(&self, file: &Path) -> &uc_rust::ProjectInfo {
        self.crate_for(file).map_or(&self.no_project, |c| &c.info)
    }

    /// Hash of a file's crate context (part of its cache key).
    pub fn hash_for(&self, file: &Path) -> u64 {
        self.crate_for(file).map_or(0, |c| c.hash)
    }
}

fn rust_crate(root: &Path, dir: &Path, manifest: &str) -> RustCrate {
    let doc: toml::Table = toml::from_str(manifest).unwrap_or_default();
    // The workspace manifest: this one, or the nearest parent manifest with `[workspace]`.
    let workspace: Option<toml::Table> = if doc.contains_key("workspace") {
        Some(doc.clone())
    } else {
        dir.ancestors().skip(1).take_while(|d| d.starts_with(root)).find_map(|d| {
            let t: toml::Table = toml::from_str(&std::fs::read_to_string(d.join("Cargo.toml")).ok()?).ok()?;
            t.contains_key("workspace").then_some(t)
        })
    };
    let ws = |path: &[&str]| -> Option<toml::Value> {
        let mut v = workspace.as_ref()?.get("workspace")?;
        for k in path {
            v = v.get(*k)?;
        }
        Some(v.clone())
    };
    let package = doc.get("package");
    let edition = match package.and_then(|p| p.get("edition")) {
        Some(toml::Value::String(e)) => e.parse().ok(),
        Some(toml::Value::Table(t)) if t.get("workspace").and_then(|w| w.as_bool()) == Some(true) => {
            ws(&["package", "edition"]).and_then(|e| e.as_str().and_then(|e| e.parse().ok()))
        }
        // Cargo's default for manifests without `edition`.
        _ if package.is_some() => Some(2015),
        _ => None,
    };
    let lints = match doc.get("lints") {
        Some(l) if l.get("workspace").and_then(|w| w.as_bool()) == Some(true) => ws(&["lints"]),
        Some(l) => Some(l.clone()),
        None => None,
    };
    let mut allowed_lints: Vec<String> = lints
        .as_ref()
        .and_then(|l| l.get("clippy"))
        .and_then(|c| c.as_table())
        .map(|t| {
            t.iter()
                .filter(|(_, v)| {
                    let level = v.as_str().or_else(|| v.get("level").and_then(|l| l.as_str()));
                    level == Some("allow")
                })
                .map(|(k, _)| k.replace('-', "_"))
                .collect()
        })
        .unwrap_or_default();
    allowed_lints.sort();
    let info = uc_rust::ProjectInfo { edition, allowed_lints };
    let hash = {
        use std::hash::{Hash, Hasher};
        let mut h = rustc_hash::FxHasher::default();
        info.hash(&mut h);
        h.finish() | 1
    };
    RustCrate { root: dir.to_path_buf(), info, hash }
}

/// `go 1.22` / `go 1.22.3` → (1, 22).
pub fn parse_go_directive(go_mod: &str) -> Option<(u32, u32)> {
    let line = go_mod.lines().map(str::trim).find(|l| l.starts_with("go ") || l.starts_with("go\t"))?;
    let v = line[2..].trim();
    let mut parts = v.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().and_then(|m| m.parse().ok()).unwrap_or(0);
    Some((major, minor))
}

#[cfg(test)]
mod tests {
    #[test]
    fn cargo_manifests() {
        let dir = std::env::temp_dir().join(format!("unc-rust-projects-{}", std::process::id()));
        let member = dir.join("crates/a");
        std::fs::create_dir_all(member.join("src")).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/*\"]\n[workspace.package]\nedition = \"2021\"\n[workspace.lints.clippy]\neq_op = \"allow\"\npedantic = { level = \"allow\", priority = -1 }\nall = \"warn\"\n",
        )
        .unwrap();
        std::fs::write(
            member.join("Cargo.toml"),
            "[package]\nname = \"a\"\nedition.workspace = true\n[lints]\nworkspace = true\n",
        )
        .unwrap();
        let file = member.join("src/lib.rs");
        let p = super::RustProjects::new(&dir, std::iter::once(file.clone()));
        let c = p.crate_for(&file).unwrap();
        assert_eq!(c.root, member);
        assert_eq!(c.info.edition, Some(2021));
        assert_eq!(c.info.allowed_lints, vec!["eq_op", "pedantic"]);
        assert_ne!(p.hash_for(&file), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn go_directive() {
        assert_eq!(super::parse_go_directive("module x\n\ngo 1.22.3\n"), Some((1, 22)));
        assert_eq!(super::parse_go_directive("module x\ngo 1.16\n"), Some((1, 16)));
        assert_eq!(super::parse_go_directive("module x\n"), None);
    }
}
