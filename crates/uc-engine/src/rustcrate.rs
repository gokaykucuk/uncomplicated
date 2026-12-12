//! Crate-level Rust analysis: checks that pair a `#[derive]` with a manual `impl` of a related
//! trait, which may live in another file of the crate. They run over the per-file summaries,
//! with files grouped by crate (the directory of the nearest `Cargo.toml`).
//!
//! Types are matched by name, so a type is only considered when its name is declared once in the
//! crate: `impl Ord for Error` can't be paired with the right `Error` when two modules declare one.

use std::path::Path;

use rustc_hash::{FxHashMap, FxHashSet};
use uc_core::issue::Location;
use uc_core::summary::{RustImpl, RustSummary};
use uc_core::{Catalog, FileIssue, Lang, Repo, RuleSet};

use crate::AnalyzedFile;
use crate::project::RustProjects;

/// Cross-file Rust rules (repository `rust`).
pub const IMPLEMENTED: &[&str] = &[ORD, HASH_EQ, TO_STRING, HASH_BORROW];

/// `derive_ord_xor_partial_ord`.
const ORD: &str = "S7417";
/// `derived_hash_with_manual_eq`.
const HASH_EQ: &str = "S7424";
/// `inherent_to_string_shadow_display`.
const TO_STRING: &str = "S7458";
/// `impl_hash_borrow_with_str_and_bytes`.
const HASH_BORROW: &str = "S7461";

struct RustFile<'a> {
    idx: usize,
    is_test: bool,
    s: &'a RustSummary,
}

/// What a crate says about one type name.
#[derive(Default)]
struct TypeFacts<'a> {
    /// Number of declarations of the name in the crate.
    decls: usize,
    /// Derived traits: (file, trait name, location of the trait in the attribute).
    derives: Vec<(usize, &'a str, Location)>,
    /// Manual trait impls.
    impls: Vec<(usize, &'a RustImpl)>,
    /// Inherent `fn to_string(&self) -> String` methods.
    to_string: Vec<(usize, Location)>,
}

impl TypeFacts<'_> {
    fn derives(&self, name: &str) -> Option<(usize, Location)> {
        self.derives.iter().find(|d| d.1 == name).map(|d| (d.0, d.2.clone()))
    }

    /// A manual impl of `name` whose generic arguments `args` accepts.
    fn manual(&self, name: &str, args: impl Fn(&str) -> bool) -> Option<(usize, Location)> {
        self.impls.iter().find(|(_, i)| i.trait_name == name && args(&i.trait_args)).map(|(f, i)| (*f, i.loc.clone()))
    }
}

pub fn run(root: &Path, files: &mut [AnalyzedFile], projects: &RustProjects, rules: &RuleSet) {
    if rules.is_empty() {
        return;
    }
    let mut crates: FxHashMap<Option<&Path>, Vec<RustFile<'_>>> = FxHashMap::default();
    for (idx, f) in files.iter().enumerate() {
        let r = &f.result;
        if r.lang != Some(Lang::Rust) {
            continue;
        }
        let Some(s) = r.summary.as_ref().and_then(|s| s.rust()) else { continue };
        let krate = projects.crate_for(&root.join(&r.path)).map(|c| c.root.as_path());
        crates.entry(krate).or_default().push(RustFile { idx, is_test: r.is_test, s });
    }
    let mut found: Vec<(usize, FileIssue)> = Vec::new();
    for (krate, cfiles) in &crates {
        let allowed: &[String] = match krate {
            Some(k) => projects.crate_for(&k.join("Cargo.toml")).map_or(&[], |c| &c.info.allowed_lints),
            None => &[],
        };
        check_crate(cfiles, rules, &mut found, allowed);
    }
    for (idx, issue) in found {
        files[idx].result.issues.push(issue);
    }
}

/// Rules whose lint Clippy never reports in `#[cfg(test)]` code, though they apply to tests
/// (`wildcard_imports` allows `use super::*` there). The rules skip such code themselves; this
/// covers files of test modules declared elsewhere.
const SKIPS_CFG_TEST: &[&str] = &["S2208"];

/// Applies what per-file analysis can't see: a crate root's (`src/lib.rs`, `src/main.rs`)
/// `#![allow(clippy::...)]` covers every module of the crate, and the files of modules declared
/// in test code (`#[cfg(test)] mod tests;`) are test code, so main-code rules don't report there.
pub fn apply_context(root: &Path, files: &mut [AnalyzedFile], projects: &RustProjects) {
    let rust: Vec<usize> = (0..files.len()).filter(|&i| files[i].result.lang == Some(Lang::Rust)).collect();
    if rust.is_empty() {
        return;
    }
    let summary = |f: &AnalyzedFile| f.result.summary.as_ref().and_then(|s| s.rust()).cloned();
    let by_path: FxHashMap<String, usize> = rust.iter().map(|&i| (files[i].result.path.clone(), i)).collect();
    // Test files: targets of test module declarations, and everything they declare in turn.
    let mut queue: Vec<usize> = Vec::new();
    for &i in &rust {
        if let Some(s) = files[i].result.summary.as_ref().and_then(|s| s.rust()) {
            for m in s.mods.iter().filter(|m| m.test || files[i].result.is_test) {
                queue.extend(m.paths.iter().filter_map(|p| by_path.get(p).copied()));
            }
        }
    }
    let mut test_files: FxHashSet<usize> = FxHashSet::default();
    while let Some(i) = queue.pop() {
        if test_files.insert(i)
            && let Some(s) = files[i].result.summary.as_ref().and_then(|s| s.rust())
        {
            for m in &s.mods {
                queue.extend(m.paths.iter().filter_map(|p| by_path.get(p).copied()));
            }
        }
    }
    // Crate roots' allows, by crate directory (relative to the analysis root).
    let crate_dir = |path: &str| -> String {
        projects
            .crate_for(&root.join(path))
            .and_then(|c| c.root.strip_prefix(root).ok())
            .map(|d| d.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default()
    };
    let join = |dir: &str, rest: &str| if dir.is_empty() { rest.to_string() } else { format!("{dir}/{rest}") };
    let mut root_allows: FxHashMap<String, Vec<String>> = FxHashMap::default();
    for &i in &rust {
        let p = files[i].result.path.as_str();
        if (p.ends_with("src/lib.rs") || p.ends_with("src/main.rs"))
            && let Some(s) = summary(&files[i])
            && !s.file_allows.is_empty()
        {
            root_allows.insert(p.to_string(), s.file_allows);
        }
    }
    let catalog = Catalog::get();
    for &i in &rust {
        let in_test_module = test_files.contains(&i) && !files[i].result.is_test;
        let path = files[i].result.path.clone();
        let dir = crate_dir(&path);
        let src = join(&dir, "src/");
        let (lib, main) = (join(&dir, "src/lib.rs"), join(&dir, "src/main.rs"));
        // Modules of the library (or of the binary when there is no library); not tests,
        // benches, examples, build scripts or other binaries.
        let allowed: &[String] = if path.starts_with(&src) && path != main && !path.starts_with(&join(&dir, "src/bin/"))
        {
            root_allows.get(if by_path.contains_key(&lib) { &lib } else { &main }).map_or(&[], |v| v)
        } else {
            &[]
        };
        if !in_test_module && allowed.is_empty() {
            continue;
        }
        files[i].result.issues.retain(|issue| {
            if issue.repo != Repo::Rust {
                return true;
            }
            if allowed.iter().any(|l| uc_rust::lints::allowed_by(&issue.rule, l)) {
                return false;
            }
            !in_test_module
                || (!SKIPS_CFG_TEST.contains(&issue.rule.as_str())
                    && catalog.rule(&issue.rule, Repo::Rust).is_none_or(|m| m.applies_to_scope(true)))
        });
    }
}

fn check_crate(files: &[RustFile<'_>], rules: &RuleSet, out: &mut Vec<(usize, FileIssue)>, allowed: &[String]) {
    let mut types: FxHashMap<&str, TypeFacts<'_>> = FxHashMap::default();
    for (fi, f) in files.iter().enumerate() {
        for t in &f.s.types {
            let e = types.entry(t.name.as_str()).or_default();
            e.decls += 1;
            e.derives.extend(t.derives.iter().map(|d| (fi, d.name.as_str(), d.loc.clone())));
        }
        for i in &f.s.impls {
            types.entry(i.self_type.as_str()).or_default().impls.push((fi, i));
        }
        for m in f.s.methods.iter().filter(|m| m.to_string_like) {
            types.entry(m.self_type.as_str()).or_default().to_string.push((fi, m.loc.clone()));
        }
    }
    let mut report = |key: &'static str, (fi, loc): (usize, Location)| {
        let f = &files[fi];
        let Some(rule) = rules.get(key) else { return };
        let is_test = f.is_test || f.s.test_lines.iter().any(|&(a, b)| (a..=b).contains(&loc.line));
        if !rule.meta.applies_to_scope(is_test) || suppressed(f.s, key, loc.line, allowed) {
            return;
        }
        out.push((f.idx, FileIssue::new(Repo::Rust, key, loc, uc_rust::lints::message(key))));
    };
    for (name, t) in &types {
        if t.decls != 1 {
            continue;
        }
        // `PartialEq<Rhs>` / `PartialOrd<Rhs>` with `Rhs` = the type itself (the default).
        let rhs_self = |args: &str| {
            let inner = args.strip_prefix('<').and_then(|a| a.strip_suffix('>')).unwrap_or(args);
            let base = inner.split('<').next().unwrap_or(inner);
            inner.is_empty() || inner == "Self" || base.rsplit("::").next() == Some(*name)
        };
        let any = |_: &str| true;
        // S7417: one of `Ord` / `PartialOrd` derived, the other implemented by hand.
        if let Some(at) = t.derives("Ord")
            && t.manual("PartialOrd", rhs_self).is_some()
        {
            report(ORD, at);
        }
        if let Some(at) = t.manual("Ord", any)
            && t.derives("PartialOrd").is_some()
        {
            report(ORD, at);
        }
        // S7424: `Hash` derived, `PartialEq` implemented by hand.
        if let Some(at) = t.derives("Hash")
            && t.manual("PartialEq", rhs_self).is_some()
        {
            report(HASH_EQ, at);
        }
        // S7458: an inherent `to_string` shadowing `Display::to_string`.
        if t.manual("Display", any).is_some() || t.derives("Display").is_some() {
            for at in &t.to_string {
                report(TO_STRING, at.clone());
            }
        }
        // S7461: `Hash` together with both `Borrow<str>` and `Borrow<[u8]>`.
        if t.manual("Borrow", |a| a == "<str>").is_some()
            && t.manual("Borrow", |a| a == "<[u8]>").is_some()
            && let Some(at) = t.manual("Hash", any).or_else(|| t.derives("Hash"))
        {
            report(HASH_BORROW, at);
        }
    }
}

/// `NOSONAR`, `#[allow(clippy::...)]` / `#[expect(...)]` around the line, or the crate's
/// `[lints.clippy]` table.
fn suppressed(s: &RustSummary, key: &str, line: u32, crate_allowed: &[String]) -> bool {
    s.nosonar.contains(&line)
        || s.allows
            .iter()
            .any(|a| (a.start_line..=a.end_line).contains(&line) && uc_rust::lints::allowed_by(key, &a.lint))
        || crate_allowed.iter().any(|l| uc_rust::lints::allowed_by(key, l))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn analyze(files: &[(&str, &str)]) -> Vec<(String, String, u32)> {
        let rules = uc_rust::RustRules::all();
        let mut analyzed: Vec<AnalyzedFile> = files
            .iter()
            .map(|(path, src)| AnalyzedFile {
                result: uc_rust::analyze(path, src, false, &rules, &uc_rust::FileOptions::default()),
                stamp: crate::cache::Stamp { hash: 0, size: 0, mtime: 0, context: 0 },
                cached: false,
            })
            .collect();
        for f in &mut analyzed {
            f.result.issues.clear();
        }
        let projects = RustProjects::new(Path::new("/nonexistent"), std::iter::empty());
        run(Path::new("/nonexistent"), &mut analyzed, &projects, &RuleSet::all(Repo::Rust, IMPLEMENTED));
        let mut out: Vec<(String, String, u32)> = analyzed
            .iter()
            .flat_map(|f| f.result.issues.iter().map(|i| (f.result.path.clone(), i.rule.clone(), i.loc.line)))
            .collect();
        out.sort();
        out
    }

    #[test]
    fn derive_and_manual_impls_across_files() {
        let types = "\
#[derive(PartialEq, Eq, Ord)]
pub struct A(u8);
#[derive(PartialEq, Eq, PartialOrd)]
pub struct B(u8);
#[derive(Hash)]
pub struct C(u8);
#[derive(Hash, PartialEq)]
pub struct D(u8);
pub struct E(String);
pub struct F(String);
#[derive(Hash, PartialEq, Eq, PartialOrd, Ord)]
pub struct G(u8);
";
        let impls = "\
impl PartialOrd for A {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> { None }
}
impl Ord for B {
    fn cmp(&self, o: &Self) -> Ordering { self.0.cmp(&o.0) }
}
impl PartialEq for C {
    fn eq(&self, o: &Self) -> bool { true }
}
impl PartialEq<u8> for D {
    fn eq(&self, o: &u8) -> bool { true }
}
impl E {
    pub fn to_string(&self) -> String { self.0.clone() }
}
impl fmt::Display for E {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { Ok(()) }
}
impl Hash for F {
    fn hash<H: Hasher>(&self, h: &mut H) {}
}
impl Borrow<str> for F {
    fn borrow(&self) -> &str { &self.0 }
}
impl Borrow<[u8]> for F {
    fn borrow(&self) -> &[u8] { self.0.as_bytes() }
}
";
        let got = analyze(&[("src/types.rs", types), ("src/impls.rs", impls)]);
        let want = [
            ("src/impls.rs", "S7417", 4),
            ("src/impls.rs", "S7458", 14),
            ("src/impls.rs", "S7461", 19),
            ("src/types.rs", "S7417", 1),
            ("src/types.rs", "S7424", 5),
        ];
        assert_eq!(got, want.map(|(p, k, l)| (p.to_string(), k.to_string(), l)));
    }

    #[test]
    fn crate_root_allows_and_test_modules() {
        // S3498 (redundant_field_names): a Clippy lint, for main code only.
        let rules = uc_rust::RustRules::new(|m| (m.key == "S3498").then(uc_core::Params::default));
        let f = |path: &str, src: &str| AnalyzedFile {
            result: uc_rust::analyze(path, src, false, &rules, &uc_rust::FileOptions::default()),
            stamp: crate::cache::Stamp { hash: 0, size: 0, mtime: 0, context: 0 },
            cached: false,
        };
        let complex = "fn f(a: u8) -> S { S { a: a } }\n";
        let mut files = vec![
            f("src/lib.rs", "#![allow(clippy::redundant_field_names)]\nmod a;\n#[cfg(test)]\nmod tests;\n"),
            f("src/a.rs", complex),
            f("src/tests.rs", &format!("mod helpers;\n{complex}")),
            f("src/tests/helpers.rs", complex),
            f("src/main.rs", complex),
            f("tests/it.rs", complex),
        ];
        assert!(
            files[1..].iter().all(|f| f.result.issues.len() == 1),
            "{:?}",
            files.iter().map(|f| &f.result.issues).collect::<Vec<_>>()
        );
        let projects = RustProjects::new(Path::new("/nonexistent"), std::iter::empty());
        apply_context(Path::new("/nonexistent"), &mut files, &projects);
        let left: Vec<&str> =
            files.iter().filter(|f| !f.result.issues.is_empty()).map(|f| f.result.path.as_str()).collect();
        // The library's allow covers its modules; main.rs and integration tests are other crates.
        assert_eq!(left, ["src/main.rs", "tests/it.rs"]);
        // Without the allow, test modules still lose main-code issues.
        files[0] = f("src/lib.rs", "mod a;\n#[cfg(test)]\nmod tests;\n");
        files[1] = f("src/a.rs", complex);
        files[2] = f("src/tests.rs", &format!("mod helpers;\n{complex}"));
        files[3] = f("src/tests/helpers.rs", complex);
        apply_context(Path::new("/nonexistent"), &mut files, &projects);
        let left: Vec<&str> =
            files.iter().filter(|f| !f.result.issues.is_empty()).map(|f| f.result.path.as_str()).collect();
        assert_eq!(left, ["src/a.rs", "src/main.rs", "tests/it.rs"]);
    }

    #[test]
    fn ambiguous_names_and_suppressions() {
        let a = "#[derive(Hash)]\npub struct X(u8);\n";
        let b = "#[derive(Hash)]\npub struct X(u8);\nimpl PartialEq for X {\n    fn eq(&self, o: &Self) -> bool { true }\n}\n";
        assert!(analyze(&[("src/a.rs", a), ("src/b.rs", b)]).is_empty());
        let allowed = "#[allow(clippy::derived_hash_with_manual_eq)]\n#[derive(Hash)]\npub struct Y(u8);\nimpl PartialEq for Y {\n    fn eq(&self, o: &Self) -> bool { true }\n}\n";
        assert!(analyze(&[("src/y.rs", allowed)]).is_empty());
        let nosonar = "#[derive(Hash)] // NOSONAR\npub struct Z(u8);\nimpl PartialEq for Z {\n    fn eq(&self, o: &Self) -> bool { true }\n}\n";
        assert!(analyze(&[("src/z.rs", nosonar)]).is_empty());
    }
}
