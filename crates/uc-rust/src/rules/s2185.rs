//! Erasing mathematical operations should not be performed (`clippy::erasing_op`).
//!
//! `x * 0`, `0 * x`, `x & 0`, `0 & x` and `0 / x` where `0` is an integer constant expression of
//! literals (`0`, `0u8`, `(1 - 1)`). Clippy doesn't evaluate named constants here, nor does this
//! rule. Clippy also skips operators whose result type differs from the other operand's; for
//! integers (what an integer `0` operand means for primitive operators) the types agree.
use crate::helpers_ops::{const_int, with_parens};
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
        let Some(op) = binary_op(node) else { return };
        let Some((l, r)) = operands(node) else { return };
        let zero = |n| const_int(ctx, n) == Some(0);
        let erasing = match op {
            "*" | "&" => zero(l) || zero(r),
            "/" => zero(l),
            _ => false,
        };
        if erasing {
            ctx.report(with_parens(ctx, node), message("S2185"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn erasing() {
        check(
            "S2185",
            r#"
fn f(a: i32, d: Duration, r: &i32) {
    let _ = a * 0; // Noncompliant {{Replace `x * 0`, `0 / x`, or `x & 0` with a direct constant value.}}
    let _ = 0 * a; // Noncompliant
    let _ = a & 0; // Noncompliant
    let _ = 0 & a; // Noncompliant
    let _ = 0 / a; // Noncompliant
    let _ = a * (0); // Noncompliant
    let _ = a * 0i32; // Noncompliant
    let _ = d * 0; // Noncompliant
    let _ = r * 0; // Noncompliant
    let _ = 0 * 8; // Noncompliant
    let _ = a * -0; // Noncompliant
    let _ = a * (1 - 1); // Noncompliant
    let _ = (a + 1) * 0x0; // Noncompliant
}

const Z: i32 = 0;

fn compliant(a: i32, fl: f64, mut b: i32) {
    let _ = a / 0;
    let _ = 0 % a;
    let _ = a | 0;
    let _ = a + 0;
    let _ = a * Z;
    let _ = fl * 0.0;
    let _ = fl * 0f64;
    let _ = a * 1;
    b *= 0;
}
"#,
        );
    }
}
