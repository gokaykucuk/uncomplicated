//! Runs rules over real code: `UNC_RUST_CORPUS=<dir> [UNC_RUST_RULES=S1764,S1656]
//! cargo test -p uc-rust corpus -- --ignored --nocapture` prints every issue (and parse errors)
//! for the `.rs` files under the directory. Use it to look at what a rule reports on real crates
//! (`~/.cargo/registry/src/*/` has plenty).

use std::path::Path;

use uc_core::Params;

use crate::{FileOptions, RustRules, analyze};

fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if p.is_dir() {
            if name != "target" && !name.starts_with('.') {
                walk(&p, out);
            }
        } else if name.ends_with(".rs") {
            out.push(p);
        }
    }
}

#[test]
#[ignore]
fn corpus() {
    let Some(dir) = std::env::var_os("UNC_RUST_CORPUS") else { return };
    let only: Option<Vec<String>> =
        std::env::var("UNC_RUST_RULES").ok().map(|s| s.split(',').map(str::to_string).collect());
    let rules = RustRules::new(|m| match &only {
        Some(keys) => keys.contains(&m.key).then(Params::default),
        None => Some(Params::default()),
    });
    let mut files = Vec::new();
    walk(Path::new(&dir), &mut files);
    files.sort();
    let (mut issues, mut errors) = (0, 0);
    let mut by_rule: std::collections::BTreeMap<String, usize> = Default::default();
    for f in &files {
        let Ok(src) = std::fs::read_to_string(f) else { continue };
        let rel = f.strip_prefix(&dir).unwrap_or(f).to_string_lossy().to_string();
        let is_test = rel.contains("/tests/") || rel.starts_with("tests/") || rel.contains("/benches/");
        let r = analyze(&rel, &src, is_test, &rules, &FileOptions { nosonar: true, cpd: false, metrics: false });
        if let Some(e) = &r.parse_error {
            errors += 1;
            println!("PARSE {rel}: {e}");
        }
        for i in &r.issues {
            issues += 1;
            *by_rule.entry(i.rule.clone()).or_default() += 1;
            println!("{rel}:{}:{} {} {}", i.loc.line, i.loc.col, i.rule, i.message);
        }
    }
    println!("{} files, {issues} issues, {errors} parse errors; by rule: {by_rule:?}", files.len());
}
