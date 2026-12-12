//! `saturating_sub` should be used to avoid subtraction underflow (Clippy
//! `inverted_saturating_sub`).
//!
//! `if a > b { b - a } else { 0 }` on unsigned integers: the subtraction is the wrong way
//! around and underflows whenever the branch is taken. Reported on the comparison operator,
//! like Clippy; the operands must be side-effect free and evidently unsigned.
use crate::helpers_cmp::{can_have_side_effects, eq_expr_value, is_unsigned, prim_type};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["if_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let (Some(cond), Some(then), Some(alt)) = (
            node.child_by_field_name("condition"),
            node.child_by_field_name("consequence"),
            node.child_by_field_name("alternative"),
        ) else {
            return;
        };
        let cond = strip_parens(cond);
        let (Some(op), Some((l, r))) = (binary_op(cond), operands(cond)) else { return };
        let (mut big, mut little) = match op {
            ">" | ">=" => (l, r),
            "<" | "<=" => (r, l),
            _ => return,
        };
        if !prim_type(ctx, l).or_else(|| prim_type(ctx, r)).is_some_and(is_unsigned)
            || can_have_side_effects(ctx, big)
            || can_have_side_effects(ctx, little)
        {
            return;
        }
        // `else if` chains never match: the else branch isn't a literal or a subtraction.
        let Some(else_block) = named(alt).into_iter().find(|c| c.kind() == "block") else { return };
        let (mut then, mut other) = (peel_blocks(then), peel_blocks(else_block));
        if is_zero(ctx, then) {
            if is_zero(ctx, other) {
                return;
            }
            std::mem::swap(&mut big, &mut little);
            std::mem::swap(&mut then, &mut other);
        }
        if !is_zero(ctx, other) || binary_op(then) != Some("-") {
            return;
        }
        let Some((sl, sr)) = operands(then) else { return };
        // `big - little` is the correct (`implicit_saturating_sub`) form.
        if eq_expr_value(ctx, sl, little)
            && eq_expr_value(ctx, sr, big)
            && let Some(op_node) = cond.child_by_field_name("operator")
        {
            ctx.report(op_node, message("S7463"));
        }
    }
}

/// `{ { e } }` → `e` (blocks without statements), parentheses removed.
fn peel_blocks(mut e: Nd<'_>) -> Nd<'_> {
    loop {
        e = strip_parens(e);
        if e.kind() != "block" {
            return e;
        }
        let items = named(e);
        match items.as_slice() {
            [only] if block_tail(e) == Some(*only) => e = *only,
            // `{ { x } }`: the inner block is parsed as a statement without `;`.
            [stmt]
                if stmt.kind() == "expression_statement"
                    && !ends_with_semicolon(*stmt)
                    && let Some(inner) = statement_expr(*stmt) =>
            {
                e = inner
            }
            _ => return e,
        }
    }
}

fn ends_with_semicolon(stmt: Nd<'_>) -> bool {
    stmt.child(stmt.child_count().saturating_sub(1)).is_some_and(|c| c.kind() == ";")
}

fn is_zero(ctx: &Ctx<'_>, e: Nd<'_>) -> bool {
    e.kind() == "integer_literal" && int_value(ctx, e) == Some(0)
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn inverted() {
        check(
            "S7463",
            r#"
struct S { n: u32 }

impl S {
    fn m(&self, a: u32) -> u32 {
        if self.n > a { a - self.n } else { 0 } // Noncompliant
    }
}

fn f(a: u32, b: u32, c: i32, d: i32, v: &[u8]) -> u32 {
    let _ = if a > b { b - a } else { 0 }; // Noncompliant {{Substitute this conditional subtraction with `saturating_sub`.}}
    let _ = if a < b { a - b } else { 0 }; // Noncompliant
    let _ = if a >= b { b - a } else { 0 }; // Noncompliant
    let _ = if a > b { 0 } else { a - b }; // Noncompliant
    let _ = if a > 3 { 3 - a } else { 0 }; // Noncompliant
    let _ = if a > b { b - a } else { 0u32 }; // Noncompliant
    let _ = if a > b { { b - a } } else { { 0 } }; // Noncompliant
    let _ = if (a > b) { (b - a) } else { 0 }; // Noncompliant
    let _ = if a > b { // Noncompliant
        b - a
    } else {
        0
    };
    let _ = if
        a > b { b - a } else { 0 }; // Noncompliant

    let _ = if a > b { a - b } else { 0 };
    let _ = if c > d { d - c } else { 0 };
    let _ = if v.len() > 3 { 3 - v.len() } else { 0 };
    let _ = if a > b { let _z = 1; b - a } else { 0 };
    let _ = if a > b { b - a } else { 1 };
    let _ = if a > b { b - a };
    let _ = if x > y { y - x } else { 0 };
    let _ = if a > b { b - a } else if a == b { 0 } else { 1 };
    let _ = if a == b { b - a } else { 0 };
    if a > b { b - a } else { 0 } // Noncompliant
}
"#,
        );
    }
}
