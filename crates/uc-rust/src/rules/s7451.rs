//! Remainder operations with `1` or `-1` should be avoided (`clippy::modulo_one`).
//!
//! `x % 1` and `x % -1` with an integer literal divisor (parentheses allowed). Like Clippy, a
//! computed divisor (`x % (2 - 1)`), a named constant, a float or a compound `x %= 1` is not
//! reported.
use crate::helpers_ops::{simple_int, with_parens};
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
        if binary_op(node) != Some("%") {
            return;
        }
        let Some((_, r)) = operands(node) else { return };
        if matches!(simple_int(ctx, r), Some(1 | -1)) {
            ctx.report(with_parens(ctx, node), message("S7451"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn modulo_one() {
        check(
            "S7451",
            r#"
fn f(a: i32, u: u32, x: i64) {
    let _ = a % 1; // Noncompliant {{Refactor the code to remove the `% 1` or `% -1` operation.}}
    let _ = a % -1; // Noncompliant
    let _ = u % 1; // Noncompliant
    let _ = a % (1); // Noncompliant
    let _ = 7 % 1; // Noncompliant
    let _ = a % 1i32; // Noncompliant
    let _ = (u as u64) % 1; // Noncompliant
}

const ONE: i32 = 1;

fn compliant(a: i32, fl: f64, mut b: i32) {
    let _ = a % 2;
    let _ = a % (2 - 1);
    let _ = a % ONE;
    let _ = fl % 1.0;
    let _ = fl % 1f64;
    let _ = 1 % a;
    b %= 1;
}
"#,
        );
    }
}
