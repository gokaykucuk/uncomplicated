//! Identical expressions should not be used on both sides of a binary operator (`clippy::eq_op`).
//!
//! Binary `==`, `!=`, `<`, `<=`, `>`, `>=`, `&&`, `||`, `&`, `|`, `^`, `-` and `/` with the same
//! side-effect-free operand on both sides (calls and macros never count as equal, like Clippy's
//! `eq_expr_value`), the identical first two arguments of `assert_eq!`/`assert_ne!` (and their
//! `debug_` forms) and `assert!(x == x)`. Not reported inside `#[test]` functions, as Clippy.
use crate::helpers_ops::{flat_tokens, in_test_fn, macro_args, same_value, tokens_pure, with_parens};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

const OPS: &[&str] = &["==", "!=", "<", "<=", ">", ">=", "&&", "||", "&", "|", "^", "-", "/"];

/// Whether two token-tree slices are the same side-effect-free expression.
fn same_tokens(ctx: &Ctx<'_>, a: &[Nd<'_>], b: &[Nd<'_>]) -> bool {
    if a.is_empty() || !tokens_pure(ctx, a) || !tokens_pure(ctx, b) {
        return false;
    }
    let (mut ta, mut tb) = (Vec::new(), Vec::new());
    flat_tokens(a, &mut ta);
    flat_tokens(b, &mut tb);
    ta.len() == tb.len() && ta.iter().zip(&tb).all(|(x, y)| ctx.text(*x) == ctx.text(*y))
}

fn report_range(ctx: &Ctx<'_>, first: Nd<'_>, last: Nd<'_>) {
    ctx.report_span(Span::new(first.start_byte() as u32, last.end_byte() as u32), message("S1764"));
}

impl Rule {
    fn check_macro(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let Some(name) = macro_name(ctx, node) else { return };
        let Some(tt) = named(node).into_iter().find(|c| c.kind() == "token_tree") else { return };
        match name {
            "assert_eq" | "assert_ne" | "debug_assert_eq" | "debug_assert_ne" => {
                let args = macro_args(tt);
                if args.len() >= 2 && same_tokens(ctx, &args[0], &args[1]) && !in_test_fn(ctx, node) {
                    report_range(ctx, args[0][0], args[1][args[1].len() - 1]);
                }
            }
            "assert" | "debug_assert" => {
                let args = macro_args(tt);
                let Some(cond) = args.first() else { return };
                // A single top-level `==` or `!=`, nothing of lower precedence around it.
                let ops: Vec<usize> =
                    cond.iter().enumerate().filter(|(_, t)| matches!(t.kind(), "==" | "!=")).map(|(i, _)| i).collect();
                if ops.len() != 1 || cond.iter().any(|t| matches!(t.kind(), "&&" | "||" | "<" | ">" | "<=" | ">=")) {
                    return;
                }
                let (l, r) = (&cond[..ops[0]], &cond[ops[0] + 1..]);
                if same_tokens(ctx, l, r) && !in_test_fn(ctx, node) {
                    report_range(ctx, l[0], r[r.len() - 1]);
                }
            }
            _ => {}
        }
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["binary_expression", "macro_invocation"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        if node.kind() == "macro_invocation" {
            self.check_macro(node, ctx);
            return;
        }
        let Some(op) = binary_op(node) else { return };
        if !OPS.contains(&op) {
            return;
        }
        let Some((l, r)) = operands(node) else { return };
        if same_value(ctx, l, r) && !in_test_fn(ctx, node) {
            ctx.report(with_parens(ctx, node), message("S1764"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn operators() {
        check(
            "S1764",
            r#"
fn f(a: i32, b: i32, s: &mut S, fl: f64, v: &[i32], p: &mut i32, o: Option<i32>) {
    let _ = a == a; // Noncompliant {{Correct expressions where identical variables are used on both sides of a binary operator.}}
    let _ = a != a; // Noncompliant
    let _ = a < a; // Noncompliant
    let _ = a >= a; // Noncompliant
    let _ = a - a; // Noncompliant
    let _ = a / a; // Noncompliant
    let _ = a & a; // Noncompliant
    let _ = a | a; // Noncompliant
    let _ = a ^ a; // Noncompliant
    let _ = (a > 1) && (a > 1); // Noncompliant
    let _ = (a > 1) || (a > 1); // Noncompliant
    let _ = s.x == s.x; // Noncompliant
    let _ = v[0] == v[0]; // Noncompliant
    let _ = (a) == a; // Noncompliant
    let _ = 1 == 1; // Noncompliant
    let _ = fl != fl; // Noncompliant
    let _ = "a" == "a"; // Noncompliant
    let _ = (a < b) == (b > a); // Noncompliant
    let _ = *p == *p; // Noncompliant
    let _ = a as i64 == a as i64; // Noncompliant
    let _ = [a, b] == [a, b]; // Noncompliant
    let _ = (a, b) == (a, b); // Noncompliant
    let _ = -a == -a; // Noncompliant
    let _ = f64::NAN == f64::NAN; // Noncompliant
    let _ = { a } == { a }; // Noncompliant
    let _ = (0..a) == (0..a); // Noncompliant
    let _ = a // Noncompliant
        == a;
    let _ = a == /* same */ a; // Noncompliant
}

fn compliant(a: i32, b: i32, s: &mut S, x: &mut Vec<i32>) {
    let _ = a + a;
    let _ = a * a;
    let _ = a % a;
    let _ = a << a;
    let _ = a == b;
    let _ = s.len() == s.len();
    let _ = x.pop() == x.pop();
    let _ = Some(a) == Some(a);
    let _ = vec![1] == vec![1];
    let _ = (|| a)() == (|| a)();
    let _ = a + b == b + a; // needs types to swap `+`
    let _ = 1.0 == 1.00; // equal values, different text
    let _ = a.0 == a.1;
}

async fn effects(f: F) -> Result<(), E> {
    let _ = f.await == f.await;
    let _ = g()? == g()?;
    Ok(())
}
"#,
        );
    }

    #[test]
    fn asserts() {
        check(
            "S1764",
            r#"
fn f(a: i32, s: &S) {
    assert_eq!(a, a); // Noncompliant
    debug_assert_ne!(s.x, s.x, "msg {}", 1); // Noncompliant
    assert_eq!(a[0], a[0]); // Noncompliant
    std::assert_eq!((a, 1), (a, 1)); // Noncompliant
    assert!(a == a); // Noncompliant
    debug_assert!(s.x != s.x, "msg"); // Noncompliant
    assert_eq!(s.len(), s.len());
    assert_eq!(f(a), f(a));
    assert_eq!(m!(a), m!(a));
    assert_eq!(a?, a?);
    assert_eq!(a, b);
    assert!(a == b);
    assert!(a == a && b);
    assert!(a.len() == a.len());
    assert_eq!(T::<A, A>::X, y); // commas of generic arguments
}
"#,
        );
    }

    #[test]
    fn test_functions_are_skipped() {
        check(
            "S1764",
            r#"
#[test]
fn t() {
    let a = 1;
    let _ = a == a;
    assert_eq!(a, a);
    let g = || a - a;
}

#[tokio::test]
async fn t2() {
    let _ = 1 == 1;
}

#[cfg(test)]
mod tests {
    fn helper(a: i32) -> bool {
        a == a // Noncompliant
    }
}
"#,
        );
    }
}
