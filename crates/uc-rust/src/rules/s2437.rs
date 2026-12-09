//! Unnecessary bit operations should not be performed (`clippy::ineffective_bit_mask`).
//!
//! For an unsigned `x`: `x | m < c` / `x ^ m < c` where `m` has only bits in the trailing zeros
//! of `c` (`x | 1 < 4` is `x < 4`), and `x | m > c` / `x ^ m > c` where `m` has only bits in the
//! trailing ones of `c` (`x | 1 > 3` is `x > 3`), with the negated forms. `m` and `c` are literal
//! expressions or constants of the file; the unsigned type must show in the syntax.
use crate::helpers_ops::{BitMask, bit_mask, reset_const_items, with_parens};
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

    fn run_once(&self, _: &Ctx<'_>) {
        reset_const_items();
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        if bit_mask(ctx, node) == Some(BitMask::Ineffective) {
            ctx.report(with_parens(ctx, node), message("S2437"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn ineffective_bit_mask() {
        check(
            "S2437",
            r#"
const LOW: u32 = 1;

fn f(u: u32, a: i32) {
    let _ = u | 2 > 3; // Noncompliant {{Remove this unnecessary bit mask operation.}}
    let _ = u | 1 > 3; // Noncompliant
    let _ = u ^ 1 < 4; // Noncompliant
    let _ = u | 1 < 4; // Noncompliant
    let x = 5u32;
    let _ = x | 1 > 3; // Noncompliant
    let _ = x | 1 >= 4; // Noncompliant
    let _ = x | 1 <= 3; // Noncompliant
    let _ = 4 > u | 1; // Noncompliant
    let _ = u | LOW > 3; // Noncompliant
    let _ = (u as u8) ^ 3 < 8; // Noncompliant
}

fn compliant(u: u32, a: i32, w: W) {
    let _ = a | 1 > 3; // signed: Clippy is silent
    let _ = w | 1 > 3; // type unknown
    let _ = u | 4 > 3; // bad, not ineffective (S7438)
    let _ = u | 4 < 4; // bad, not ineffective
    let _ = u | 2 < 3;
    let _ = u & 1 > 3;
    let _ = u | 1 == 3;
    let _ = 5 | 1 > 3;
}
"#,
        );
    }
}
