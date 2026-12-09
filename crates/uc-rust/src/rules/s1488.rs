//! Local variables should not be declared and then immediately returned (Clippy
//! `let_and_return`).
//!
//! Clippy reports the tail expression of a block that only returns the variable the statement
//! before it declares: `let x = expr; x`. Not when the `let` has a type, an `else`, attributes,
//! a pattern other than a name, a comment before the tail, or an initializer that is a macro call
//! (from another crate). Before edition 2024, a temporary borrowed by the initializer would live
//! until the end of the block once inlined, so Clippy also skips initializers calling a function
//! whose result borrows; without signatures, only calls known to return owned values pass.
use crate::helpers_flow::{has_attributes, is_prim, only_whitespace_between};
use crate::prelude::*;
use std::cell::OnceCell;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

/// Methods whose result never borrows (std signatures without lifetimes in the output).
fn is_owned_method(name: &str) -> bool {
    name.starts_with("is_")
        || name.starts_with("checked_")
        || name.starts_with("wrapping_")
        || name.starts_with("saturating_")
        || name.starts_with("overflowing_")
        || matches!(
            name,
            "len"
                | "to_string"
                | "to_owned"
                | "to_vec"
                | "clone"
                | "cloned"
                | "copied"
                | "collect"
                | "count"
                | "sum"
                | "product"
                | "unwrap"
                | "expect"
                | "unwrap_or"
                | "unwrap_or_default"
                | "unwrap_or_else"
                | "unwrap_err"
                | "expect_err"
                | "into"
                | "try_into"
                | "parse"
                | "map"
                | "map_err"
                | "map_or"
                | "map_or_else"
                | "and_then"
                | "or_else"
                | "ok"
                | "err"
                | "ok_or"
                | "ok_or_else"
                | "filter"
                | "into_iter"
                | "rev"
                | "enumerate"
                | "zip"
                | "chain"
                | "take"
                | "skip"
                | "step_by"
                | "abs"
                | "min"
                | "max"
                | "pow"
                | "sqrt"
                | "to_lowercase"
                | "to_uppercase"
                | "to_ascii_lowercase"
                | "to_ascii_uppercase"
                | "join"
                | "contains"
                | "starts_with"
                | "ends_with"
                | "eq"
                | "ne"
                | "cmp"
                | "partial_cmp"
                | "fold"
                | "any"
                | "all"
                | "position"
                | "nth"
                | "next"
                | "max_by_key"
                | "min_by_key"
                | "max_by"
                | "min_by"
                | "replace"
                | "insert"
                | "remove"
                | "pop"
                | "to_path_buf"
                | "round"
                | "floor"
                | "ceil"
                | "trunc"
                | "powi"
                | "powf"
                | "signum"
        )
}

/// Owned std types whose constructors return no borrow.
fn is_owned_type(t: &str) -> bool {
    is_prim(t)
        || matches!(
            t,
            "String"
                | "Vec"
                | "Box"
                | "HashMap"
                | "HashSet"
                | "BTreeMap"
                | "BTreeSet"
                | "VecDeque"
                | "PathBuf"
                | "Rc"
                | "Arc"
        )
}

/// Whether a call certainly returns a value that borrows nothing.
fn call_returns_owned(ctx: &Ctx<'_>, call: Nd<'_>) -> bool {
    if let Some(m) = method_call(ctx, call) {
        return is_owned_method(m.name);
    }
    let Some(path) = call_path(ctx, call) else { return false };
    let segs: Vec<&str> = path.split("::").collect();
    let last = *segs.last().unwrap_or(&"");
    if matches!(
        path.as_str(),
        "std::option::Option::Some" | "std::result::Result::Ok" | "std::result::Result::Err" | "std::mem::take"
    ) || is_std(&path, "cmp::max")
        || is_std(&path, "cmp::min")
        || last == "default"
    {
        return true;
    }
    // `String::new()`, `Vec::with_capacity(n)`, `u64::from(x)`.
    segs.len() >= 2 && matches!(last, "new" | "with_capacity" | "from") && is_owned_type(segs[segs.len() - 2])
}

/// Whether the initializer may return a borrow of a temporary (Clippy's `last_statement_borrows`,
/// which looks at the signatures of the functions called, closures excluded).
fn may_borrow(ctx: &Ctx<'_>, init: Nd<'_>) -> bool {
    let mut stack = vec![init];
    while let Some(n) = stack.pop() {
        match n.kind() {
            "closure_expression" => continue,
            "macro_invocation" | "await_expression" => return true,
            "call_expression" if !call_returns_owned(ctx, n) => return true,
            _ => {}
        }
        let mut c = n.walk();
        stack.extend(n.named_children(&mut c));
    }
    false
}

/// Names of the macros defined in this file with `macro_rules!` (local macros: Clippy looks
/// through those).
fn local_macros<'t>(ctx: &Ctx<'t>) -> FxHashSet<&'t str> {
    if memchr::memmem::find(ctx.src.as_bytes(), b"macro_rules").is_none() {
        return FxHashSet::default();
    }
    ctx.nodes
        .iter()
        .filter(|n| n.kind() == "macro_definition")
        .filter_map(|n| n.child_by_field_name("name"))
        .map(|nm| ctx.text(nm))
        .collect()
}

fn check_block<'t>(ctx: &Ctx<'t>, node: Nd<'t>, macros: &OnceCell<FxHashSet<&'t str>>) {
    let Some(tail) = block_tail(node) else { return };
    let ret = strip_parens(tail);
    if ret.kind() != "identifier" {
        return;
    }
    let Some(stmt) = tail.prev_sibling().filter(|s| s.kind() == "let_declaration") else { return };
    let (Some(pattern), Some(init)) = (stmt.child_by_field_name("pattern"), stmt.child_by_field_name("value")) else {
        return;
    };
    if pattern.kind() != "identifier"
        || ctx.text(pattern) != ctx.text(ret)
        || stmt.child_by_field_name("type").is_some()
        || stmt.child_by_field_name("alternative").is_some()
        || has_attributes(stmt)
        || !only_whitespace_between(ctx, stmt, tail)
    {
        return;
    }
    let init = strip_parens(init);
    if init.kind() == "macro_invocation"
        && !macro_name(ctx, init).is_some_and(|m| macros.get_or_init(|| local_macros(ctx)).contains(m))
    {
        return;
    }
    if ctx.file.edition.is_none_or(|e| e < 2024) && may_borrow(ctx, init) {
        return;
    }
    ctx.report(tail, message("S1488"));
}

impl RustRule for Rule {
    // One walk per file, so that the file's macros are collected at most once.
    fn run_once(&self, ctx: &Ctx<'_>) {
        let macros = OnceCell::new();
        for &node in &ctx.nodes {
            if node.kind() == "block" {
                check_block(ctx, node, &macros);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::analyze::ProjectInfo;
    use crate::test_util::*;

    #[test]
    fn let_and_return() {
        check(
            "S1488",
            r#"
macro_rules! five { () => { 5 } }

fn f1() -> String {
    let x = String::new();
    x // Noncompliant {{Remove the `let` statement and return the expression directly.}}
}
fn f2(a: i32) -> i32 {
    let mut y = a + 1;
    (y) // Noncompliant
}
fn f3(s: &str) -> usize {
    let n = s.len();

    n // Noncompliant
}
fn f4() -> i32 {
    let v = {
        let x = 5; x // Noncompliant
    };
    let c = || {
        let y = 3;
        y // Noncompliant
    };
    let w = if v > 1 {
        let z = unsafe { 1 };
        z // Noncompliant
    } else {
        0
    };
    let m = five!();
    m // a local macro may borrow a temporary before edition 2024
}
fn f5(s: &str) -> Result<i32, E> {
    let r = Ok(s.parse::<i32>()? + 1);
    r // Noncompliant
}
fn f6(o: Option<&str>) -> String {
    let r = o.map(|s| s.trim().to_string()).unwrap_or_default();
    r // Noncompliant
}

// Typed, `let`-`else`, patterns, attributes, comments, other tails.
fn c1() -> String {
    let x: String = String::new();
    x
}
fn c2(o: Option<i32>) -> i32 {
    let Some(x) = o else { return 0 };
    x
}
fn c3() -> (i32, i32) {
    let (a, b) = (1, 2);
    (a, b)
}
fn c4() -> i32 {
    #[allow(unused)]
    let x = 1;
    x
}
fn c5() -> i32 {
    let x = 1;
    // why
    x
}
fn c6() -> i32 {
    let x = 1;
    return x;
}
fn c7() -> i32 {
    let ref x = 1;
    *x
}
fn c8(a: i32) -> i32 {
    let x = a;
    let y = 2;
    x
}
// Macros from other crates.
fn c9() -> String {
    let s = format!("{}", 1);
    s
}
// Before edition 2024: initializers that may borrow a temporary.
fn c10(v: &[i32]) -> i32 {
    let x = v.iter().sum();
    x
}
fn c11(m: &Mutex<i32>) -> i32 {
    let v = *m.lock().unwrap();
    v
}
fn c12(s: &S) -> usize {
    let n = s.compute();
    n
}
fn c13() -> usize {
    let n = take(format!("a"));
    n
}
"#,
        );
    }

    #[test]
    fn edition_2024() {
        let p = ProjectInfo { edition: Some(2024), ..Default::default() };
        check_project(
            "S1488",
            &p,
            r#"
macro_rules! five { () => { 5 } }
fn f() -> i32 {
    let m = five!();
    m // Noncompliant
}
fn c10(v: &[i32]) -> i32 {
    let x = v.iter().sum();
    x // Noncompliant
}
fn c11(m: &Mutex<i32>) -> i32 {
    let v = *m.lock().unwrap();
    v // Noncompliant
}
fn c13() -> usize {
    let n = take(format!("a"));
    n // Noncompliant
}
fn c9() -> String {
    let s = format!("{}", 1);
    s
}
"#,
        );
    }
}
