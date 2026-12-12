//! Mathematical constants should not be hardcoded (`clippy::approx_constant`).
//!
//! Float literals that approximate a constant of `std::f64::consts` (Clippy's table and
//! precision rule: at least the constant's minimum number of characters, and equal to the
//! constant truncated or rounded to the literal's precision). Literals in the arguments of macros
//! known to take expressions (`assert_eq!`, `println!`, `vec!`...) count, as Clippy sees them.
//! `EULER_GAMMA` and `GOLDEN_RATIO` need Rust 1.94, which Clippy checks against the crate's MSRV;
//! without it they are not reported.
use std::f64::consts as f64c;
use std::sync::LazyLock;

use crate::helpers_ops::literal_is_expression;
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

/// (constant, minimum characters of the literal), in Clippy's order.
const KNOWN_CONSTS: [(f64, usize); 19] = [
    (f64c::E, 4),
    (f64c::FRAC_1_PI, 4),
    (f64c::FRAC_1_SQRT_2, 5),
    (f64c::FRAC_2_PI, 5),
    (f64c::FRAC_2_SQRT_PI, 5),
    (f64c::FRAC_PI_2, 5),
    (f64c::FRAC_PI_3, 5),
    (f64c::FRAC_PI_4, 5),
    (f64c::FRAC_PI_6, 5),
    (f64c::FRAC_PI_8, 5),
    (f64c::LN_2, 5),
    (f64c::LN_10, 5),
    (f64c::LOG2_10, 5),
    (f64c::LOG2_E, 5),
    (f64c::LOG10_2, 5),
    (f64c::LOG10_E, 5),
    (f64c::PI, 3),
    (f64c::SQRT_2, 5),
    (f64c::TAU, 3),
];

/// `KNOWN_CONSTS` with each constant's `to_string()`.
static CONSTS: LazyLock<Vec<(f64, String, usize)>> =
    LazyLock::new(|| KNOWN_CONSTS.iter().map(|&(c, min)| (c, c.to_string(), min)).collect());

fn count_digits_after_dot(input: &str) -> usize {
    input.find('.').map_or(0, |i| input.len() - i - 1)
}

/// Clippy's `is_approx_const`: `value` (the literal without suffix and underscores) has at least
/// `min_digits + 1` characters and is the constant truncated or rounded to its precision.
fn is_approx_const(constant: f64, const_str: &str, value: &str, f_value: &str, min_digits: usize) -> bool {
    if value.len() <= min_digits {
        false
    } else if f_value.len() > min_digits && const_str.starts_with(f_value) {
        true
    } else {
        let round_const = format!("{constant:0w$.p$}", w = value.len(), p = count_digits_after_dot(value));
        value == round_const
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["float_literal"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let text = ctx.text(node);
        let digits = &text[..text.len() - literal_suffix(ctx, node).map_or(0, str::len)];
        let value: String = digits.chars().filter(|c| *c != '_').collect();
        if value.len() <= 3 {
            return;
        }
        let Ok(v) = value.parse::<f64>() else { return };
        // A match is the constant truncated or rounded to at least one decimal: within 0.1.
        let near: Vec<_> = CONSTS.iter().filter(|(c, _, _)| (v - c).abs() < 0.1).collect();
        if near.is_empty() {
            return;
        }
        let f_value = v.to_string();
        if near.iter().any(|(c, s, min)| is_approx_const(*c, s, &value, &f_value, *min))
            && literal_is_expression(ctx, node)
        {
            ctx.report(node, message("S6164"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn approx_constant() {
        check(
            "S6164",
            r#"
fn f(x: f64) {
    let _ = 3.14; // Noncompliant {{Replace approximate floating-point literals with their corresponding predefined constants from the standard library.}}
    let _ = 3.141; // Noncompliant
    let _ = 3.14f32; // Noncompliant
    let _ = 3.14_f64; // Noncompliant
    let _ = 3.1_4; // Noncompliant
    let _ = 3.142; // Noncompliant
    let _ = 3.1416; // Noncompliant
    let _ = 3.14159265358979; // Noncompliant
    let _ = 2.718; // Noncompliant
    let _ = 0.3183; // Noncompliant
    let _ = 0.318; // Noncompliant
    let _ = 1.4142; // Noncompliant
    let _ = 0.7071; // Noncompliant
    let _ = 0.69315; // Noncompliant
    let _ = 6.28; // Noncompliant
    let _ = 1.5708; // Noncompliant
    let _ = 3.32193; // Noncompliant
    let _ = 0.30103; // Noncompliant
    let _ = 2.30259; // Noncompliant
    let _ = 1.44270; // Noncompliant
    let _ = 0.43429; // Noncompliant
    let _ = 0.785398; // Noncompliant
    let _ = 1.0472; // Noncompliant
    let _ = 0.5236; // Noncompliant
    let _ = 0.39270; // Noncompliant
    let _ = 1.12838; // Noncompliant
    let _ = 0.63662; // Noncompliant
    let _ = -3.14; // Noncompliant
    let _ = 3.14e0; // Noncompliant
    let _ = 314.0e-2; // Noncompliant
    let _ = 3.1400; // Noncompliant
    println!("{}", 3.14); // Noncompliant
    assert!((x - 2.71828).abs() < 1e-6); // Noncompliant
    match x { 3.14 => {}, _ => {} } // Noncompliant
}

fn compliant() {
    let _ = 3.15;
    let _ = 2.72;
    let _ = 0.693;
    let _ = 1.618;
    let _ = 1.61803; // GOLDEN_RATIO needs Rust 1.94
    let _ = 0.57722; // EULER_GAMMA needs Rust 1.94
    let _ = 3.0;
    let _ = 3;
    let _ = 0.5;
    let _ = 3.1;
    quote! { 3.14 };
}

macro_rules! pi { () => { 3.14159 }; }

#[doc = "3.14"]
const D: () = ();
"#,
        );
    }
}
