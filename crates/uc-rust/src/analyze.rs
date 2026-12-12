use std::cell::RefCell;

use tree_sitter::Parser;
use uc_core::{FileIssue, FileResult, Lang, LineIndex, Scope, issue::SecondaryLoc};

use crate::{Ctx, FileInfo, LANGUAGE, RustRules, metrics};

#[derive(Debug, Clone)]
pub struct FileOptions {
    pub nosonar: bool,
    pub cpd: bool,
    pub metrics: bool,
}

impl Default for FileOptions {
    fn default() -> Self {
        Self { nosonar: true, cpd: true, metrics: true }
    }
}

/// What a file's crate says about it: its `Cargo.toml` edition and the Clippy lints the crate
/// allows in `[lints.clippy]` (or `[workspace.lints.clippy]` when inherited).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct ProjectInfo {
    pub edition: Option<u16>,
    /// Lint or group names (no `clippy::` prefix) set to `allow`.
    pub allowed_lints: Vec<String>,
}

thread_local! {
    static PARSER: RefCell<Parser> = RefCell::new({
        let mut p = Parser::new();
        p.set_language(&LANGUAGE).expect("tree-sitter-rust");
        p
    });
}

/// `UNC_PROFILE=1`: nanoseconds spent in parse, index, rules, metrics, cpd (summed over threads).
pub static PHASES: [std::sync::atomic::AtomicU64; 5] = [const { std::sync::atomic::AtomicU64::new(0) }; 5];
static PROFILING: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var_os("UNC_PROFILE").is_some());

fn phase(i: usize, t: std::time::Instant) -> std::time::Instant {
    if *PROFILING {
        PHASES[i].fetch_add(t.elapsed().as_nanos() as u64, std::sync::atomic::Ordering::Relaxed);
    }
    std::time::Instant::now()
}

static RULE_TIMES: std::sync::LazyLock<Option<Vec<std::sync::atomic::AtomicU64>>> = std::sync::LazyLock::new(|| {
    std::env::var_os("UNC_PROFILE").map(|_| (0..crate::rules::REGISTRY.len()).map(|_| Default::default()).collect())
});

/// Per-rule profile: (key, nanoseconds), slowest first.
pub fn profile_report() -> Vec<(&'static str, u64)> {
    let Some(p) = RULE_TIMES.as_ref() else { return Vec::new() };
    let mut v: Vec<_> = crate::rules::REGISTRY
        .iter()
        .zip(p)
        .map(|((k, _), t)| (*k, t.load(std::sync::atomic::Ordering::Relaxed)))
        .collect();
    v.sort_by_key(|e| std::cmp::Reverse(e.1));
    v
}

/// Analyzes one Rust file of a crate with no known `Cargo.toml` settings.
pub fn analyze(path: &str, src: &str, is_test: bool, rules: &RustRules, opts: &FileOptions) -> FileResult {
    analyze_with(path, src, is_test, rules, opts, &ProjectInfo::default())
}

/// The syntax errors, as sonar-rust's S2260 reports them: (node to report on, message) for every
/// error and missing node, except inside errors attached as extra nodes.
fn syntax_errors<'t>(ctx: &Ctx<'t>) -> Vec<(tree_sitter::Node<'t>, String)> {
    let hidden = crate::metrics::hidden(ctx);
    let mut out = Vec::new();
    for (k, &n) in ctx.nodes.iter().enumerate() {
        if hidden.get(k).copied().unwrap_or(false) {
            continue;
        }
        if n.is_error() {
            out.push((n, "A syntax error occurred during parsing.".to_string()));
        } else if n.is_missing() {
            let sexp = n.to_sexp();
            let what = sexp.trim_start_matches('(').trim_end_matches(')').to_lowercase();
            // A missing node has no extent: report on its previous sibling or its parent.
            let at = n.prev_sibling().filter(|p| !p.is_error() && !p.is_missing()).or_else(|| n.parent()).unwrap_or(n);
            out.push((at, format!("A syntax error occurred during parsing: {what}.")));
        }
    }
    out
}

/// Analyzes one Rust file.
pub fn analyze_with(
    path: &str,
    src: &str,
    is_test: bool,
    rules: &RustRules,
    opts: &FileOptions,
    project: &ProjectInfo,
) -> FileResult {
    let mut result = FileResult { path: path.to_string(), lang: Some(Lang::Rust), is_test, ..FileResult::default() };
    let lines = LineIndex::new(src);
    let t = std::time::Instant::now();
    let Some(tree) = parse(src) else {
        result.parse_error = Some("parse failed".into());
        result.metrics.lines = lines.line_count();
        return result;
    };
    let t = phase(0, t);
    let root = tree.root_node();
    let ctx = Ctx::new(src, root, FileInfo { path, is_test, edition: project.edition }, &lines);
    let t = phase(1, t);

    // tree-sitter-rust misses some valid syntax (attributes in a few expression positions,
    // unusual macro token trees, extern types): a file with a syntax error is still analyzed,
    // but issues inside the items that contain an error are dropped (they would be noise).
    let mut poisoned: Vec<(usize, usize)> = Vec::new();
    let mut parse_issues = Vec::new();
    if root.has_error() {
        let mut errors = syntax_errors(&ctx);
        if errors.is_empty() {
            errors.push((root, "A syntax error occurred during parsing.".into()));
        }
        let line = errors[0].0.start_position().row + 1;
        result.parse_error = Some(format!("recovered syntax error at line {line}"));
        if rules.rules.iter().any(|r| r.key == "S2260") {
            parse_issues = errors
                .into_iter()
                .map(|(at, message)| FileIssue {
                    repo: uc_core::Repo::Rust,
                    rule: "S2260".to_string(),
                    message,
                    loc: lines.location(crate::ctx::span(at)),
                    secondary: Vec::new(),
                    gap: None,
                })
                .collect();
        }
        poisoned = error_items(&ctx);
    }

    // Main-code rules still run in a main file's inline test modules (their issues there are
    // dropped below); test-code rules run in main files that have test modules.
    let has_tests = !is_test && !ctx.test_ranges().is_empty();
    let active: Vec<bool> = rules
        .rules
        .iter()
        .map(|r| {
            (r.meta.applies_to_scope(is_test) || (has_tests && r.meta.scope == Scope::Tests))
                && !crate_allows(project, r.key)
        })
        .collect();
    let prof = RULE_TIMES.as_ref();
    let mut local = prof.map(|_| vec![0u64; rules.rules.len()]);
    for (i, r) in rules.rules.iter().enumerate() {
        if active[i] {
            ctx.rule.set(r.key);
            let t0 = local.as_ref().map(|_| std::time::Instant::now());
            r.rule.run_once(&ctx);
            if let (Some(l), Some(t0)) = (local.as_mut(), t0) {
                l[i] += t0.elapsed().as_nanos() as u64;
            }
        }
    }
    for node in &ctx.nodes {
        if !node.is_named() {
            continue;
        }
        // ERROR nodes have kind id `u16::MAX`.
        let Some(subscribed) = rules.dispatch.get(node.kind_id() as usize) else { continue };
        for &ri in subscribed {
            let ri = ri as usize;
            if active[ri] {
                let r = &rules.rules[ri];
                ctx.rule.set(r.key);
                let t0 = local.as_ref().map(|_| std::time::Instant::now());
                r.rule.run(*node, &ctx);
                if let (Some(l), Some(t0)) = (local.as_mut(), t0) {
                    l[ri] += t0.elapsed().as_nanos() as u64;
                }
            }
        }
    }
    if let (Some(p), Some(l)) = (prof, local) {
        for (i, ns) in l.into_iter().enumerate() {
            let slot = crate::rules::REGISTRY.iter().position(|(k, _)| *k == rules.rules[i].key).unwrap();
            p[slot].fetch_add(ns, std::sync::atomic::Ordering::Relaxed);
        }
    }

    let t = phase(2, t);
    if opts.metrics {
        result.metrics = metrics::compute(&ctx);
    } else {
        result.metrics.lines = lines.line_count();
    }
    let t = phase(3, t);
    if opts.cpd && !is_test {
        result.cpd = metrics::cpd_tokens(&ctx);
    }
    phase(4, t);

    let mut nosonar: Vec<u32> = if opts.nosonar {
        ctx.comments.iter().filter(|c| ctx.text(**c).contains("NOSONAR")).map(|c| ctx.line(*c)).collect()
    } else {
        Vec::new()
    };
    nosonar.sort_unstable();
    nosonar.dedup();
    let allows = crate::suppress::allows(&ctx);
    result.summary = Some(uc_core::summary::Summary::Rust(crate::summary::summarize(&ctx, nosonar.clone(), &allows)));
    let tests = ctx.test_ranges().to_vec();
    let scope_of = |key: &str| rules.rules.iter().find(|r| r.key == key).map(|r| r.meta.scope);
    let mut issues = ctx.issues.into_inner();
    issues.sort_by_key(|i| (i.span.start, i.span.end, i.rule));
    issues.dedup_by(|a, b| !a.distinct && a.rule == b.rule && a.span == b.span && a.message == b.message);
    crate::taint::drop_syntactic_duplicates(&mut issues);
    result.issues = issues
        .into_iter()
        .filter(|i| {
            let at = i.span.start as usize;
            // S3776 is computed like sonar-rust's, around errors too.
            if i.rule != "S3776" && poisoned.iter().any(|&(a, b)| a <= at && at < b) {
                return false;
            }
            let in_tests = is_test || tests.iter().any(|&(a, b)| a <= at && at < b);
            match scope_of(i.rule) {
                Some(Scope::Main) if in_tests => false,
                Some(Scope::Tests) if !in_tests => false,
                _ => !allows.iter().any(|a| a.start <= at && at < a.end && crate::lints::allowed_by(i.rule, &a.lint)),
            }
        })
        .filter_map(|i| {
            let loc = lines.location(i.span);
            if nosonar.binary_search(&loc.line).is_ok() {
                return None;
            }
            Some(FileIssue {
                repo: uc_core::Repo::Rust,
                rule: i.rule.to_string(),
                message: i.message,
                loc,
                secondary: i
                    .secondary
                    .into_iter()
                    .map(|s| SecondaryLoc { loc: lines.location(s.span), message: s.message })
                    .collect(),
                gap: i.gap,
            })
        })
        .collect();
    result.issues.extend(parse_issues);
    result
}

/// Parses Rust source. Edition 2015 code may call the `try!` macro, which the grammar (2018+,
/// where `try` is a keyword) rejects: on a syntax error, retry with `try!` respelled `trx!`
/// (same length, so positions are unchanged; rules read text from the original source).
fn parse(src: &str) -> Option<tree_sitter::Tree> {
    let tree = PARSER.with_borrow_mut(|p| p.parse(src, None))?;
    if !tree.root_node().has_error() || !src.contains("try!") {
        return Some(tree);
    }
    let mut bytes = src.as_bytes().to_vec();
    let mut i = 0;
    while let Some(j) = memchr::memmem::find(&bytes[i..], b"try!") {
        let at = i + j;
        let prev = at.checked_sub(1).map(|k| bytes[k]);
        if !prev.is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'#') {
            bytes[at + 2] = b'x';
        }
        i = at + 4;
    }
    let alt = String::from_utf8(bytes).ok()?;
    let retry = PARSER.with_borrow_mut(|p| p.parse(&alt, None))?;
    Some(if retry.root_node().has_error() { tree } else { retry })
}

/// Byte ranges of the items (functions, impls, modules...) that contain a syntax error, or of
/// the error itself at the top level.
fn error_items(ctx: &Ctx<'_>) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for &n in &ctx.nodes {
        if !(n.is_error() || n.is_missing()) {
            continue;
        }
        let item = ctx.ancestors(n).find(|a| {
            matches!(
                a.kind(),
                "function_item"
                    | "impl_item"
                    | "trait_item"
                    | "mod_item"
                    | "struct_item"
                    | "enum_item"
                    | "union_item"
                    | "macro_definition"
                    | "const_item"
                    | "static_item"
                    | "use_declaration"
                    | "type_item"
                    | "foreign_mod_item"
                    | "function_signature_item"
            )
        });
        let r = item.unwrap_or(n);
        out.push((r.start_byte(), r.end_byte().max(r.start_byte() + 1)));
    }
    out
}

/// Whether the crate's `[lints.clippy]` table allows the lint behind `key`.
fn crate_allows(project: &ProjectInfo, key: &str) -> bool {
    project.allowed_lints.iter().any(|l| crate::lints::allowed_by(key, l))
}
