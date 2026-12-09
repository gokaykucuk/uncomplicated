//! Empty statements should be removed (Clippy `unnecessary_semicolon`).
//!
//! Clippy reports the `;` after an `if` or `match` statement of type `()`. Without types, the
//! `if`/`match` must be `()` by its syntax: an `if` without `else`, or branches that are blocks
//! without a value, `()`, assignments, `return`/`break`/`continue`, `panic!`-like or
//! `println!`-like macros. Like Clippy, the last statement of a block is skipped when removing the
//! `;` would change it: when the block doesn't have type `()`, and before edition 2024 when the
//! condition or scrutinee may create a temporary that lives longer in a tail expression.
use crate::helpers_flow::{UnitKind, has_attributes, if_chain, stmt_diverges, stmts_and_tail, unit_kind};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

/// The statement before an `empty_statement`, comments skipped.
fn prev_statement<'t>(n: Nd<'t>) -> Option<Nd<'t>> {
    let mut cur = n.prev_sibling();
    while let Some(p) = cur {
        if !matches!(p.kind(), "line_comment" | "block_comment") {
            return Some(p);
        }
        cur = p.prev_sibling();
    }
    None
}

/// Whether nothing but comments and empty statements follow `n` in its block.
fn is_last(n: Nd<'_>) -> bool {
    let mut cur = n.next_sibling();
    while let Some(s) = cur {
        if !matches!(s.kind(), "line_comment" | "block_comment" | "empty_statement" | "}") {
            return false;
        }
        cur = s.next_sibling();
    }
    true
}

/// Whether the expression may create a temporary whose lifetime would be extended to the end of
/// the block if it became the tail expression (editions before 2024): any call or macro in the
/// conditions, the scrutinee or the branch values.
fn may_leak_temporary(ctx: &Ctx<'_>, e: Nd<'_>) -> bool {
    let creates = |n: Nd<'_>| {
        std::iter::once(n)
            .chain(ctx.descendants(n))
            .any(|d| matches!(d.kind(), "call_expression" | "macro_invocation" | "await_expression"))
    };
    match e.kind() {
        "if_expression" => {
            let chain = if_chain(e);
            chain.conds.iter().any(|c| creates(*c))
                || chain.blocks.iter().chain(chain.else_block.iter()).any(|b| stmts_and_tail(*b).1.is_some_and(creates))
        }
        _ => e.child_by_field_name("value").is_none_or(creates),
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["empty_statement"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let Some(stmt) = prev_statement(node) else { return };
        if stmt.kind() != "expression_statement"
            || crate::helpers_flow::has_own_semicolon(stmt)
            || ctx.parent(stmt).is_none_or(|p| p.kind() != "block")
        {
            return;
        }
        let Some(expr) = helpers::first_named(stmt) else { return };
        if !matches!(expr.kind(), "if_expression" | "match_expression")
            || has_attributes(stmt)
            || unit_kind(ctx, expr) != UnitKind::Unit
        {
            return;
        }
        if is_last(node) {
            let Some(block) = ctx.parent(stmt) else { return };
            // A block that already diverges has type `!`, not `()`.
            let mut earlier = helpers::named(block).into_iter().take_while(|s| *s != stmt);
            if earlier.any(|s| stmt_diverges(ctx, s)) {
                return;
            }
            if ctx.file.edition.is_none_or(|e| e < 2024) && may_leak_temporary(ctx, expr) {
                return;
            }
        }
        ctx.report_span(Span::new(expr.end_byte() as u32, node.end_byte() as u32), message("S1116"));
    }
}

#[cfg(test)]
mod tests {
    use crate::analyze::ProjectInfo;
    use crate::test_util::*;

    #[test]
    fn unnecessary_semicolon() {
        check(
            "S1116",
            r#"
fn f(a: i32, o: Option<i32>) {
    if a > 1 {
        g();
    }; // Noncompliant {{Remove this semicolon.}}
    match a {
        1 => { g(); }
        _ => {}
    } /* c */ ; // Noncompliant
    if let Some(x) = o {
        g();
    } else {
        h();
    }; // Noncompliant
    match a { 1 => return, _ => () }; // Noncompliant
    if a > 1 { return; } else { g(); }; // Noncompliant
    if a > 1 { g(); } else if a > 2 {} else { panic!() }; // Noncompliant
    match a { 1 => println!("x"), _ => x = 1 }; // Noncompliant
    let c = || {
        if a > 1 { g(); }; // Noncompliant
    };
    let v = {
        if a > 1 { g(); }; // Noncompliant
        5
    };

    // Not `()`, or unknown.
    match a {
        1 => n(),
        _ => 2,
    };
    if a > 1 { 1 } else { 2 };
    match a { 1 => g(), _ => g() };
    if a > 1 { g() } else {};
    // Loops and blocks: rustfmt removes those.
    for i in 0..1 {};
    loop { break; };
    {
        g();
    };
    // Attributes.
    #[allow(unused)]
    if a > 1 {
        g();
    };
    // No semicolon, or an extra empty statement.
    if a > 1 {}
    g();;
    if a > 1 { return; } else { return; };
}

fn last(a: i32) {
    if a > 1 { return; } else { return; };
}

fn last2(a: i32, m: &Mutex<i32>) {
    g();
    match a {
        1 => {}
        _ => {}
    }; // Noncompliant
}

fn last3(m: &Mutex<i32>) {
    match *m.lock().unwrap() {
        1 => {}
        _ => {}
    };
}

fn last4(a: i32) {
    return;
    if a > 1 {};
}
"#,
        );
    }

    #[test]
    fn edition_2024() {
        let p = ProjectInfo { edition: Some(2024), ..Default::default() };
        check_project(
            "S1116",
            &p,
            r#"
fn last3(m: &Mutex<i32>) {
    match *m.lock().unwrap() {
        1 => {}
        _ => {}
    }; // Noncompliant
}
"#,
        );
    }
}
