//! `checked_add` and `overflowing_add` should be used to prevent overflows (Clippy
//! `panicking_overflow_checks`).
//!
//! C-style overflow checks on unsigned integers (`a + b < a`, `a > a + b`, `a - b > a`,
//! `a < a - b`) panic in debug builds instead of detecting the overflow. All operands must
//! evidently have the same unsigned type (typed bindings, suffixed literals, casts...).
use crate::helpers_cmp::{eq_expr_value, is_unsigned, prim_type};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["binary_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let Some((l, r)) = operands(node) else { return };
        let (lt, gt) = match binary_op(node) {
            Some("<") => (strip_parens(l), strip_parens(r)),
            Some(">") => (strip_parens(r), strip_parens(l)),
            _ => return,
        };
        // `a + b < other` or `other < a - b`.
        let (sum, other, commutative) = if binary_op(lt) == Some("+") {
            (lt, gt, true)
        } else if binary_op(gt) == Some("-") {
            (gt, lt, false)
        } else {
            return;
        };
        let Some((a, b)) = operands(sum) else { return };
        // `same` is the operand repeated on the other side, `rest` the other operand.
        let (same, rest) = if eq_expr_value(ctx, a, other) {
            (a, b)
        } else if commutative && eq_expr_value(ctx, b, other) {
            (b, a)
        } else {
            return;
        };
        let Some(ty) = prim_type(ctx, same).or_else(|| prim_type(ctx, other)) else { return };
        if is_unsigned(ty) && (prim_type(ctx, rest) == Some(ty) || is_unsuffixed_int(ctx, rest)) {
            ctx.report(node, message("S7444"));
        }
    }
}

fn is_unsuffixed_int(ctx: &Ctx<'_>, e: Nd<'_>) -> bool {
    let e = strip_parens(e);
    e.kind() == "integer_literal" && literal_suffix(ctx, e).is_none()
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn overflow_checks() {
        check(
            "S7444",
            r#"
struct S { n: u32 }

impl S {
    fn m(&self, a: u32) -> bool {
        self.n + a < self.n // Noncompliant
    }
}

fn g(s: &S, a: u32) -> bool {
    s.n + a < s.n // Noncompliant
}

fn f(a: u32, b: u32, c: i32, d: i32, r: &u32, u: usize, v: &[u8], w: u64) {
    let _ = a + b < a; // Noncompliant {{Use safe methods like `checked_add` or `overflowing_add` instead of C-style overflow checks.}}
    let _ = a + b < b; // Noncompliant
    let _ = a > a + b; // Noncompliant
    let _ = a > b + a; // Noncompliant
    let _ = a - b > a; // Noncompliant
    let _ = a < a - b; // Noncompliant
    let _ = a + 1 < a; // Noncompliant
    let _ = a + b < (a); // Noncompliant
    let _ = (a + b) < a; // Noncompliant
    let _ = u + 1 < u; // Noncompliant
    let _ = v.len() + u < u; // Noncompliant
    let _ = w + 1u64 < w; // Noncompliant

    let _ = b - a > a;
    let _ = a + b <= a;
    let _ = a + b >= a;
    let _ = c + d < c;
    let _ = a + r < a;
    let _ = a.wrapping_add(b) < a;
    let _ = x + y < x;
    let _ = a + y < a;
    let _ = g() + a < g();
    let _ = a + b < c;
}
"#,
        );
    }
}
