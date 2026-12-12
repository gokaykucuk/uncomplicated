//! Test harness for Rust rules: `// Noncompliant` annotations, same syntax as the JS and Go
//! harnesses (`// Noncompliant {{message}}`, `// Noncompliant 2`, `// Noncompliant@+1`).

use tree_sitter::Parser;
use uc_core::{Catalog, FileResult, LineIndex, Params, Scope};

use crate::analyze::ProjectInfo;
use crate::{Ctx, FileInfo, FileOptions, LANGUAGE, RustRules, analyze_with};

struct Expect {
    line: u32,
    count: u32,
    messages: Vec<String>,
}

fn expectations(code: &str) -> Vec<Expect> {
    let mut out: Vec<Expect> = Vec::new();
    for (i, text) in code.lines().enumerate() {
        let Some(pos) = text.find("Noncompliant") else { continue };
        let mut rest = &text[pos + "Noncompliant".len()..];
        let mut line = i as u32 + 1;
        if let Some(r) = rest.strip_prefix('@') {
            let end = r.find(|c: char| !(c.is_ascii_digit() || c == '+' || c == '-')).unwrap_or(r.len());
            let spec = &r[..end];
            line = if let Some(n) = spec.strip_prefix('+') {
                line + n.parse::<u32>().unwrap()
            } else if let Some(n) = spec.strip_prefix('-') {
                line - n.parse::<u32>().unwrap()
            } else {
                spec.parse().unwrap()
            };
            rest = &r[end..];
        }
        let count = rest.split_whitespace().next().and_then(|w| w.parse::<u32>().ok()).unwrap_or(1);
        let mut messages = Vec::new();
        let mut m = rest;
        while let Some(s) = m.find("{{") {
            let e = m[s..].find("}}").map(|e| s + e).expect("unterminated {{");
            messages.push(m[s + 2..e].to_string());
            m = &m[e + 2..];
        }
        if let Some(ex) = out.iter_mut().find(|e| e.line == line) {
            ex.count += count;
            ex.messages.extend(messages);
        } else {
            out.push(Expect { line, count, messages });
        }
    }
    out
}

/// Runs one rule (default parameters) over `code` and returns the raw result.
pub fn run(key: &str, code: &str) -> FileResult {
    run_full(key, serde_json::json!({}), &ProjectInfo::default(), code)
}

fn run_full(key: &str, params: serde_json::Value, project: &ProjectInfo, code: &str) -> FileResult {
    let meta = Catalog::get().rule(key, uc_core::Repo::Rust).unwrap_or_else(|| panic!("{key} not in Rust catalog"));
    let params = Params(params.as_object().cloned().unwrap_or_default());
    let rules = RustRules::new(|m| (m.key == key).then(|| params.clone()));
    assert_eq!(rules.len(), 1, "{key} is not implemented");
    let is_test = meta.scope == Scope::Tests;
    let opts = FileOptions { nosonar: true, cpd: false, metrics: false };
    analyze_with(if is_test { "tests/x.rs" } else { "src/x.rs" }, code, is_test, &rules, &opts, project)
}

/// Checks the `// Noncompliant` annotations of `code` against rule `key` with default parameters.
pub fn check(key: &str, code: &str) {
    check_with(key, serde_json::json!({}), code);
}

/// Like `check`, with rule parameters.
pub fn check_with(key: &str, params: serde_json::Value, code: &str) {
    check_full(key, params, &ProjectInfo::default(), code);
}

/// Like `check`, for a crate with this `Cargo.toml` context (edition, allowed lints).
pub fn check_project(key: &str, project: &ProjectInfo, code: &str) {
    check_full(key, serde_json::json!({}), project, code);
}

fn check_full(key: &str, params: serde_json::Value, project: &ProjectInfo, code: &str) {
    let res = run_full(key, params, project, code);
    if key != "S2260" {
        assert!(res.parse_error.is_none(), "parse error in test code: {:?}", res.parse_error);
    }
    let expected = expectations(code);
    let actual: Vec<(u32, String)> = res.issues.iter().map(|i| (i.loc.line, i.message.clone())).collect();
    let mut errors = Vec::new();
    for e in &expected {
        let got: Vec<&String> = actual.iter().filter(|(l, _)| *l == e.line).map(|(_, m)| m).collect();
        if got.len() as u32 != e.count {
            errors.push(format!("line {}: expected {} issue(s), got {} {:?}", e.line, e.count, got.len(), got));
        }
        for m in &e.messages {
            if !got.contains(&m) {
                errors.push(format!("line {}: expected message {:?}, got {:?}", e.line, m, got));
            }
        }
    }
    for (l, m) in &actual {
        if !expected.iter().any(|e| e.line == *l) {
            errors.push(format!("line {l}: unexpected issue {m:?}"));
        }
    }
    assert!(errors.is_empty(), "{key}:\n  {}", errors.join("\n  "));
}

/// Parses `code` and calls `f` with its context (for helper tests).
pub fn with_ctx(code: &str, f: impl FnOnce(&Ctx<'_>)) {
    let mut p = Parser::new();
    p.set_language(&LANGUAGE).unwrap();
    let tree = p.parse(code, None).unwrap();
    assert!(!tree.root_node().has_error(), "parse error: {}", tree.root_node().to_sexp());
    let lines = LineIndex::new(code);
    let ctx = Ctx::new(code, tree.root_node(), FileInfo { path: "src/x.rs", is_test: false, edition: None }, &lines);
    f(&ctx);
}

/// S-expression of `code` (for figuring out tree shapes while writing a rule).
pub fn sexp(code: &str) -> String {
    let mut p = Parser::new();
    p.set_language(&LANGUAGE).unwrap();
    p.parse(code, None).unwrap().root_node().to_sexp()
}
