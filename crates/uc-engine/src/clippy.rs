//! Import of Clippy reports (`cargo clippy --message-format=json`), like sonar-rust's
//! `sonar.rust.clippyReport.reportPaths`: Clippy sees types and expanded macros, so it finds what
//! the syntactic rules can't. A diagnostic becomes an issue of the Sonar rule its lint maps to
//! (with Sonar's message) when that rule is enabled, its primary span is in an analyzed file,
//! and no native issue of the rule is already on that line.

use std::path::Path;

use rustc_hash::{FxHashMap, FxHashSet};
use uc_core::issue::Location;
use uc_core::{FileIssue, Lang, Repo, RuleSet};

use crate::AnalyzedFile;

/// Imports the reports matching `patterns`; returns warnings.
pub fn import(root: &Path, patterns: &[String], files: &mut [AnalyzedFile], rules: &RuleSet) -> Vec<String> {
    let mut warnings = Vec::new();
    if patterns.is_empty() || rules.is_empty() {
        return warnings;
    }
    let by_path: FxHashMap<&str, usize> = files
        .iter()
        .enumerate()
        .filter(|(_, f)| f.result.lang == Some(Lang::Rust))
        .map(|(i, f)| (f.result.path.as_str(), i))
        .collect();
    let mut found: Vec<(usize, FileIssue)> = Vec::new();
    let mut seen: FxHashSet<(usize, &'static str, u32, u32)> = FxHashSet::default();
    for pattern in patterns {
        let paths = crate::coverage::expand(root, pattern);
        if paths.is_empty() {
            warnings.push(format!("clippy report not found: {pattern}"));
        }
        for path in paths {
            let text = match std::fs::read_to_string(&path) {
                Ok(t) => t,
                Err(e) => {
                    warnings.push(format!("{}: {e}", path.display()));
                    continue;
                }
            };
            let mut unknown_files = 0;
            for line in text.lines() {
                let Some(d) = diagnostic(line) else { continue };
                let Some(lint) = uc_rust::lints::by_lint(&d.lint) else { continue };
                let Some(rule) = rules.get(lint.key) else { continue };
                let Some(&idx) = resolve(&by_path, &d.file, d.package_dir.as_deref()) else {
                    unknown_files += 1;
                    continue;
                };
                let r = &files[idx].result;
                let s = r.summary.as_ref().and_then(|s| s.rust());
                let is_test =
                    r.is_test || s.is_some_and(|s| s.test_lines.iter().any(|&(a, b)| (a..=b).contains(&d.loc.line)));
                if !rule.meta.applies_to_scope(is_test)
                    || s.is_some_and(|s| s.nosonar.contains(&d.loc.line))
                    || r.issues.iter().any(|i| i.rule == lint.key && i.loc.line == d.loc.line)
                    || !seen.insert((idx, lint.key, d.loc.line, d.loc.col))
                {
                    continue;
                }
                let message = if lint.message.is_empty() { d.message.clone() } else { lint.message.to_string() };
                found.push((idx, FileIssue::new(Repo::Rust, lint.key, d.loc, message)));
            }
            if unknown_files > 0 {
                warnings.push(format!(
                    "{}: {unknown_files} diagnostics on files that were not analyzed",
                    path.strip_prefix(root).unwrap_or(&path).display()
                ));
            }
        }
    }
    for (idx, issue) in found {
        files[idx].result.issues.push(issue);
    }
    warnings
}

struct Diagnostic {
    /// Directory of the package's `Cargo.toml`.
    package_dir: Option<String>,
    lint: String,
    message: String,
    file: String,
    loc: Location,
}

/// One `compiler-message` line with a lint code and a primary span.
fn diagnostic(line: &str) -> Option<Diagnostic> {
    if !line.contains("\"compiler-message\"") {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    let m = v.get("message")?;
    let lint = m.get("code")?.get("code")?.as_str()?.to_string();
    let span =
        m.get("spans")?.as_array()?.iter().find(|s| s.get("is_primary").and_then(|p| p.as_bool()) == Some(true))?;
    let num = |k: &str| span.get(k).and_then(|n| n.as_u64()).map(|n| n as u32);
    let line_start = num("line_start")?;
    let loc = Location {
        line: line_start,
        col: num("column_start")?.saturating_sub(1),
        end_line: num("line_end").unwrap_or(line_start),
        end_col: num("column_end").map_or(0, |c| c.saturating_sub(1)),
    };
    let package_dir = v
        .get("manifest_path")
        .and_then(|p| p.as_str())
        .map(|p| p.replace('\\', "/"))
        .and_then(|p| p.rsplit_once('/').map(|(d, _)| d.to_string()));
    Some(Diagnostic {
        package_dir,
        lint,
        message: m.get("message").and_then(|s| s.as_str()).unwrap_or_default().to_string(),
        file: span.get("file_name")?.as_str()?.replace('\\', "/"),
        loc,
    })
}

/// The analyzed file a reported path names. Cargo reports paths relative to the workspace root,
/// which may be a subdirectory of the analyzed root, or absolute, possibly from another checkout
/// (CI). The path as is, else the longest suffix of the path joined to the package directory
/// that is an analyzed file.
fn resolve<'a>(by_path: &'a FxHashMap<&str, usize>, file: &str, package_dir: Option<&str>) -> Option<&'a usize> {
    let file = file.trim_start_matches("./");
    if let Some(i) = by_path.get(file) {
        return Some(i);
    }
    let full = match package_dir {
        Some(dir) if !file.starts_with('/') && !file.contains(':') => format!("{dir}/{file}"),
        _ => file.to_string(),
    };
    let mut p = full.as_str();
    loop {
        p = &p[p.find('/')? + 1..];
        if let Some(i) = by_path.get(p) {
            return Some(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, src: &str) -> AnalyzedFile {
        let mut result = uc_rust::analyze(path, src, false, &uc_rust::RustRules::new(|_| None), &Default::default());
        // A native issue of the rule on line 2.
        let loc = Location { line: 2, col: 4, end_line: 2, end_col: 10 };
        result.issues.push(FileIssue::new(Repo::Rust, "S1764", loc, "native"));
        AnalyzedFile { result, stamp: crate::cache::Stamp { hash: 0, size: 0, mtime: 0, context: 0 }, cached: false }
    }

    fn msg(lint: &str, file: &str, line: u32) -> String {
        format!(
            r#"{{"reason":"compiler-message","package_id":"x","manifest_path":"/ci/ws/crates/a/Cargo.toml","target":{{}},"message":{{"code":{{"code":"{lint}","explanation":null}},"level":"warning","message":"clippy says","spans":[{{"file_name":"{file}","is_primary":false,"line_start":1,"line_end":1,"column_start":1,"column_end":2}},{{"file_name":"{file}","is_primary":true,"line_start":{line},"line_end":{line},"column_start":5,"column_end":9}}]}}}}"#
        )
    }

    #[test]
    fn imports_mapped_lints() {
        let dir = std::env::temp_dir().join(format!("unc-clippy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let report = [
            msg("clippy::eq_op", "crates/a/src/lib.rs", 2),
            msg("clippy::eq_op", "crates/a/src/lib.rs", 2),
            msg("clippy::absurd_extreme_comparisons", "/ci/ws/crates/a/src/lib.rs", 3),
            msg("clippy::absurd_extreme_comparisons", "src/lib.rs", 5),
            msg("clippy::needless_return", "crates/a/src/lib.rs", 3),
            msg("dead_code", "crates/a/src/lib.rs", 3),
            msg("clippy::eq_op", "crates/a/src/other.rs", 3),
            r#"{"reason":"build-finished","success":true}"#.to_string(),
        ]
        .join("\n");
        std::fs::write(dir.join("clippy.json"), report).unwrap();
        let src = "fn f(a: u8) -> bool {\n    a == a\n        && a > 255 // NOSONAR\n        || a > 255\n        || a > 255\n}\n";
        let mut files = vec![file("crates/a/src/lib.rs", src)];
        assert_eq!(files[0].result.issues.len(), 1);
        let rules = RuleSet::all(Repo::Rust, &["S1764", "S2198"]);
        let warnings = import(&dir, &["clippy.json".to_string()], &mut files, &rules);
        let got: Vec<(&str, u32, u32)> =
            files[0].result.issues.iter().map(|i| (i.rule.as_str(), i.loc.line, i.loc.col)).collect();
        // Line 2: native S1764 already there; line 3: NOSONAR; line 5 via the `src/lib.rs` suffix.
        assert_eq!(got, vec![("S1764", 2, 4), ("S2198", 5, 4)]);
        assert_eq!(files[0].result.issues[1].message, uc_rust::lints::message("S2198"));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(import(&dir, &["missing.json".to_string()], &mut files, &rules)[0].contains("not found"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
