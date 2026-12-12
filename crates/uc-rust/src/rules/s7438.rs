//! Incompatible bit masks should not be used in comparisons (`clippy::bad_bit_mask`).
//!
//! `x & m == c` with `m & c != c`, `x | m == c` with `m | c != c`, `x & 0 <cmp> c`, and for
//! unsigned `x`: `x & m < c` with `m < c`, `x | m < c` with `m >= c`, `x & m > c` with `m <= c`,
//! `x | m > c` with `m > c` (and the negated forms). `m` and `c` are literal expressions or
//! constants of the file; ordering comparisons need the unsigned type to show in the syntax.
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
        if bit_mask(ctx, node) == Some(BitMask::Bad) {
            ctx.report(with_parens(ctx, node), message("S7438"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn bad_bit_mask() {
        check(
            "S7438",
            r#"
const M: u32 = 0b10;
const N: u32 = M | 1;
struct S;
impl S {
    const K: u32 = 4;
    fn g(u: u32) -> bool {
        u & Self::K == 1 // Noncompliant
    }
}

fn f(a: i32, u: u32, b: u8) {
    let _ = u & 2 == 3; // Noncompliant {{Correct this bit mask to ensure the comparison does not always yield the same result.}}
    let _ = u & 2 != 3; // Noncompliant
    let _ = u & 2 < 3; // Noncompliant
    let _ = u & 2 >= 3; // Noncompliant
    let _ = u & 1 > 1; // Noncompliant
    let _ = u & 1 <= 1; // Noncompliant
    let _ = u | 1 == 0; // Noncompliant
    let _ = u | 1 != 0; // Noncompliant
    let _ = u | 1 < 1; // Noncompliant
    let _ = u | 1 > 0; // Noncompliant
    let _ = u & 0 == 0; // Noncompliant
    let _ = a & 0 == 0; // Noncompliant
    let _ = a & 0 < 5; // Noncompliant
    let _ = a & 2 == 3; // Noncompliant
    let _ = 3 == u & 2; // Noncompliant
    let _ = 2 & u == 3; // Noncompliant
    let _ = u & (1 << 1) == 3; // Noncompliant
    let _ = u & M == 1; // Noncompliant
    let _ = u & N == 4; // Noncompliant
    let _ = u & S::K == 1; // Noncompliant
    let _ = u & 2 == M | 1; // Noncompliant
    let _ = 3 < u & 2; // Noncompliant
    let _ = b & 4 == 5; // Noncompliant
    let _ = u ^ 0 < 0; // Noncompliant
    let _ = (u & 2) == 3; // Noncompliant
    let _ = a | 1 == 0; // Noncompliant
    let x = 5u32;
    let _ = x | 4 < 4; // Noncompliant
    let _ = (x as u64) & 3 > 3; // Noncompliant
}

fn compliant(a: i32, u: u32, w: W) {
    let _ = u & 3 == 1;
    let _ = u | 2 == 2;
    let _ = u | 2 == 3;
    let _ = a & 2 < 3; // signed: Clippy is silent
    let _ = w & 2 < 3; // type unknown
    let _ = u & 2 == -1; // negative constant
    let _ = u ^ 1 == 3;
    let _ = u & 6 == 2;
    let _ = u & f() == 3;
    let _ = u & UNKNOWN == 3;
    let _ = u & 2 == 2;
    let _ = u | 1 > 3; // ineffective, not bad (S2437)
}

fn generic<const M: u32>(u: u32) -> bool {
    u & M == 1
}
"#,
        );
    }
}
