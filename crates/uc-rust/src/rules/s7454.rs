//! Numeric literal suffixes should not be mistyped (`clippy::mistyped_literal_suffixes`).
//!
//! An unsuffixed integer literal whose last `_` group is `8`, `16`, `32` or `64` and whose value
//! before it fits the type (`2_32` → `2_i32`, `250_8` → `250_u8`), or a float exponent ending in
//! `_32` or `_64` (`1e1_64` → `1e1_f64`). Floats with a fraction and no exponent (`1.5_32`) are
//! not reported, as in Clippy. Like `S2148`, literals in macro arguments are checked only for
//! macros known to take expressions, and never in attributes or `macro_rules!` definitions.
use crate::helpers_ops::{is_mistyped_suffix, literal_is_expression, num_lit};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["integer_literal", "float_literal"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        if !ctx.text(node).contains('_') {
            return;
        }
        if num_lit(ctx, node).is_some_and(|l| is_mistyped_suffix(&l)) && literal_is_expression(ctx, node) {
            ctx.report(node, message("S7454"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn mistyped_suffixes() {
        check(
            "S7454",
            r#"
fn f() {
    let _ = 2_32; // Noncompliant {{Use the correct suffix for this literal to represent the intended value.}}
    let _ = 250_8; // Noncompliant
    let _ = 1_64; // Noncompliant
    let _ = 1_16; // Noncompliant
    let _ = 1_8; // Noncompliant
    let _ = 1.0e1_32; // Noncompliant
    let _ = 1e1_64; // Noncompliant
    let _ = 0x1_8; // Noncompliant
    let _ = 1234567_32; // Noncompliant
    let _ = 1_32_32; // Noncompliant
    let _ = 4294967295_32; // Noncompliant
    let _ = 18446744073709551615_64; // Noncompliant
    let _ = 2_147_483_648_32; // Noncompliant
    let _ = -2_32; // Noncompliant
    let _ = 1e10_32; // Noncompliant
    println!("{}", 2_32); // Noncompliant
    let _ = [0u8; 2_32]; // Noncompliant
}

fn compliant() {
    let _ = 1_000_8; // 1000 fits no 8-bit type
    let _ = 300_8;
    let _ = 2_128;
    let _ = 1.5_32;
    let _ = 1_8u8;
    let _ = 4294967296_32;
    let _ = 1_32.0;
    let _ = 7_7;
    let _ = 123456_8;
    let _ = 1.0e1_8;
    let _ = 1_32e1;
    let _ = 1_000_000;
    let _ = 0x1_u8;
}
"#,
        );
    }
}
