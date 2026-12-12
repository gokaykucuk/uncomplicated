//! Unit values should not be compared (Clippy `unit_cmp`).
//!
//! Comparisons whose left operand evidently has type `()` (`()`, a block ending with a
//! statement, a call of a unit function of this file...), and `assert_eq!`-family assertions
//! whose first argument is such a value (unless an argument is a literal `()` or `{}`, which
//! Clippy accepts).
use crate::helpers_loops::{callee_sigs_by_name, is_plain_macro_name, is_unit_value, reset_index};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["binary_expression", "macro_invocation"]
    }

    fn run_once(&self, _: &Ctx<'_>) {
        reset_index();
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        if node.kind() == "binary_expression" {
            if matches!(binary_op(node), Some("==" | "!=" | "<" | "<=" | ">" | ">="))
                && let Some((l, _)) = operands(node)
                && is_unit_value(ctx, l)
            {
                ctx.report(node, message("S7423"));
            }
            return;
        }
        if is_std_assert_eq(ctx, node)
            && let Some(args) = macro_args(ctx, node)
            && args.len() >= 2
            && !args[..2].iter().any(|a| is_unit_literal(ctx, a))
            && unit_tokens(ctx, &args[0])
        {
            ctx.report(node, message("S7423"));
        }
    }
}

/// `assert_eq!`, `assert_ne!`, `debug_assert_eq!`, `debug_assert_ne!` of std (not e.g.
/// `pretty_assertions`).
fn is_std_assert_eq(ctx: &Ctx<'_>, mac: Nd<'_>) -> bool {
    let Some(m) = mac.child_by_field_name("macro") else { return false };
    let path = path_text(ctx, m);
    let name = last_segment(&path);
    if !matches!(name, "assert_eq" | "assert_ne" | "debug_assert_eq" | "debug_assert_ne") {
        return false;
    }
    if path.contains("::") {
        return ["std::", "core::", "::std::", "::core::"]
            .iter()
            .any(|p| path.starts_with(p) && path.matches("::").count() <= 2);
    }
    imports(ctx).get(name).is_none_or(|full| full.starts_with("std::") || full.starts_with("core::"))
}

/// Arguments of a macro call: the tokens between top-level commas.
fn macro_args<'t>(ctx: &Ctx<'t>, mac: Nd<'t>) -> Option<Vec<Vec<Nd<'t>>>> {
    let mut c = mac.walk();
    let tt = mac.children(&mut c).find(|c| c.kind() == "token_tree")?;
    let toks = ctx.children(tt);
    let inner = toks.get(1..toks.len().checked_sub(1)?)?;
    let mut args = vec![Vec::new()];
    for t in inner {
        if t.kind() == "," {
            args.push(Vec::new());
        } else if !matches!(t.kind(), "line_comment" | "block_comment") {
            args.last_mut()?.push(*t);
        }
    }
    if args.last().is_some_and(Vec::is_empty) {
        args.pop();
    }
    Some(args)
}

/// `()` or `{}` (Clippy's `is_unit_expr`).
fn is_unit_literal(ctx: &Ctx<'_>, arg: &[Nd<'_>]) -> bool {
    if let [t] = arg
        && t.kind() == "token_tree"
    {
        let text: String = ctx.text(*t).chars().filter(|c| !c.is_whitespace()).collect();
        return text == "()" || text == "{}";
    }
    false
}

/// Whether the tokens of a macro argument evidently have type `()`: a `{ ...; }` block that
/// completes, a call of a unit function of this file (`f(..)`, `self.f(..)`), or a local bound
/// to a unit value.
fn unit_tokens(ctx: &Ctx<'_>, arg: &[Nd<'_>]) -> bool {
    match arg {
        [t] if t.kind() == "token_tree" => {
            let toks = ctx.children(*t);
            if toks.first().is_none_or(|o| o.kind() != "{") || toks.len() < 3 {
                return false;
            }
            let body = &toks[1..toks.len() - 1];
            if body.last().is_none_or(|l| l.kind() != ";") {
                return false;
            }
            // No jumps, and only macros known to complete.
            for &tok in ctx.tokens_in(*t) {
                let tok = ctx.nodes[tok as usize];
                match tok.kind() {
                    "return" | "break" | "continue" | "?" | "loop" | "yield" => return false,
                    "!" => {
                        let Some(prev) = tok.prev_sibling() else { return false };
                        if prev.kind() == "identifier" && !is_plain_macro_name(ctx, ctx.text(prev)) {
                            return false;
                        }
                    }
                    _ => {}
                }
            }
            true
        }
        [id] if id.kind() == "identifier" => is_unit_value(ctx, *id),
        [f, args] if f.kind() == "identifier" && is_paren_tree(ctx, *args) => {
            callee_sigs_by_name(ctx, *f, ctx.text(*f), false).is_some_and(|s| s.iter().all(|s| s.returns_unit()))
        }
        [s, dot, f, args]
            if s.kind() == "self" && dot.kind() == "." && f.kind() == "identifier" && is_paren_tree(ctx, *args) =>
        {
            callee_sigs_by_name(ctx, *f, ctx.text(*f), true).is_some_and(|s| s.iter().all(|s| s.returns_unit()))
        }
        _ => false,
    }
}

fn is_paren_tree(ctx: &Ctx<'_>, t: Nd<'_>) -> bool {
    t.kind() == "token_tree" && ctx.text(t).starts_with('(')
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn unit_comparisons() {
        check(
            "S7423",
            r#"
fn foo() {}
fn bar() -> i32 { 1 }
struct T;
impl T {
    fn unit(&self) {}
    fn cmp(&self) -> bool {
        self.unit() == self.unit() // Noncompliant
    }
}

fn f() {
    if { foo(); } == { foo(); } {} // Noncompliant {{Remove comparisons and asserts involving the unit type `()`.}}
    let a = () == (); // Noncompliant
    let b = foo() == foo(); // Noncompliant
    let c = foo() < (); // Noncompliant
    let d = () != foo(); // Noncompliant
    let x = ();
    let e = x == (); // Noncompliant
    let g = { foo() } == (); // Noncompliant
    let h = bar() == 1;
    let i = (bar(), 1) == (1, 1);
    let j = { return; } == ();
    let k = unknown() == ();
    let l = { m!(); } == ();
    let n = { match x { _ => 1 } } == 1;
    let o = { if x { foo(); } } == (); // Noncompliant
}

fn asserts() {
    assert_eq!({ foo(); }, { foo(); }); // Noncompliant
    assert_eq!(foo(), foo()); // Noncompliant
    assert_ne!(foo(), foo()); // Noncompliant
    debug_assert_eq!(foo(), foo()); // Noncompliant
    std::assert_eq!(foo(), foo(), "msg {}", 1); // Noncompliant
    let x = ();
    assert_eq!(x, foo()); // Noncompliant
    assert_eq!(foo(), ());
    assert_eq!((), ());
    assert_eq!({}, foo());
    assert_eq!(bar(), 1);
    assert_eq!({ panic!(); }, foo());
    assert!(foo() == ());
}
"#,
        );
    }

    #[test]
    fn other_assert_macros() {
        check(
            "S7423",
            r#"
use pretty_assertions::assert_eq;
fn foo() {}
fn f() {
    assert_eq!(foo(), foo());
}
"#,
        );
    }
}
