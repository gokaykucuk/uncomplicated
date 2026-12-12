//! "while" loop counters should not have floating type (Clippy `while_float`).
//!
//! A `while` condition (not `while let`) that is a binary expression whose two operands are
//! evidently floats: float literals, `as f32`/`as f64` casts, `f64::MAX`-like constants, float
//! locals, and arithmetic or well-known float methods on those.
use crate::helpers_loops::{file_index, reset_index};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["while_expression"]
    }

    fn run_once(&self, _: &Ctx<'_>) {
        reset_index();
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let Some(cond) = node.child_by_field_name("condition") else { return };
        let bin = strip_parens(cond);
        if bin.kind() != "binary_expression" {
            return;
        }
        let Some((l, r)) = operands(bin) else { return };
        if is_float(ctx, l, 0) && is_float(ctx, r, 0) {
            ctx.report(cond, message("S2193"));
        }
    }
}

/// Float methods (on a float receiver, or as `f64::name(x)`) that return a float.
const FLOAT_METHODS: &[&str] = &[
    "abs",
    "sqrt",
    "cbrt",
    "powi",
    "powf",
    "exp",
    "exp2",
    "exp_m1",
    "ln",
    "ln_1p",
    "log",
    "log2",
    "log10",
    "sin",
    "cos",
    "tan",
    "asin",
    "acos",
    "atan",
    "atan2",
    "sinh",
    "cosh",
    "tanh",
    "asinh",
    "acosh",
    "atanh",
    "floor",
    "ceil",
    "round",
    "round_ties_even",
    "trunc",
    "fract",
    "signum",
    "recip",
    "to_degrees",
    "to_radians",
    "min",
    "max",
    "minimum",
    "maximum",
    "clamp",
    "mul_add",
    "hypot",
    "copysign",
    "rem_euclid",
    "div_euclid",
    "abs_sub",
];

fn is_float_type(t: &str) -> bool {
    matches!(t, "f32" | "f64")
}

fn is_float(ctx: &Ctx<'_>, e: Nd<'_>, depth: u32) -> bool {
    if depth > 4 {
        return false;
    }
    let e = strip_parens(e);
    match e.kind() {
        "float_literal" => true,
        "integer_literal" => literal_suffix(ctx, e).is_some_and(is_float_type),
        "type_cast_expression" => e.child_by_field_name("type").is_some_and(|t| is_float_type(ctx.text(t))),
        "unary_expression" => matches!(unary(e), Some(("-", x)) if is_float(ctx, x, depth + 1)),
        "binary_expression" => {
            matches!(binary_op(e), Some("+" | "-" | "*" | "/" | "%"))
                && operands(e).is_some_and(|(l, r)| is_float(ctx, l, depth + 1) && is_float(ctx, r, depth + 1))
        }
        "scoped_identifier" => {
            // `f64::MAX`, `std::f64::consts::PI`, `f32::EPSILON`.
            let path = path_text(ctx, e);
            let last = last_segment(&path);
            path.split("::").any(is_float_type)
                && last.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        }
        "identifier" => {
            let Some(b) = scope::binding_of(ctx, e) else { return is_float_const(ctx, ctx.text(e)) };
            match (b.ty, b.init) {
                (Some(t), _) => is_float_type(ctx.text(t)),
                (None, Some(i)) => is_float(ctx, i, depth + 1),
                _ => false,
            }
        }
        "call_expression" => {
            if let Some(m) = method_call(ctx, e) {
                return m.turbofish.is_none()
                    && FLOAT_METHODS.contains(&m.name)
                    && is_float(ctx, m.receiver, depth + 1);
            }
            // `f64::from(x)`, `f64::sqrt(x)`, `f64::from_bits(b)`.
            let Some(f) = e.child_by_field_name("function") else { return false };
            if f.kind() != "scoped_identifier" {
                return false;
            }
            let path = path_text(ctx, f);
            let Some((ty, name)) = path.rsplit_once("::") else { return false };
            is_float_type(last_segment(ty)) && (matches!(name, "from" | "from_bits") || FLOAT_METHODS.contains(&name))
        }
        _ => false,
    }
}

/// A `const`/`static` of this file typed `f32`/`f64`, or a float constant imported from std
/// (`use std::f64::consts::PI`).
fn is_float_const(ctx: &Ctx<'_>, name: &str) -> bool {
    if let Some(types) = file_index(ctx).consts.get(name) {
        return types.iter().all(|t| is_float_type(t));
    }
    imports(ctx).get(name).is_some_and(|path| {
        path.split("::").any(is_float_type)
            && last_segment(path).chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    })
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn float_conditions() {
        check(
            "S2193",
            r#"
use std::f64::consts::PI;
const LIMIT: f32 = 2.0;
const COUNT: usize = 2;

fn f(k: i32, limit: f64) {
    let x = 0.5f64;
    let mut y = 0.0;
    while y < x { y += 0.1; } // Noncompliant {{Avoid using floating-point numbers as loop counters.}}
    while 0.1 < 0.2 {} // Noncompliant
    let z = 1.0;
    while y < z * 2.0 { y += 0.1; } // Noncompliant
    while (y as f32) < 3.0 { y += 0.1; } // Noncompliant
    while (k as f64) < 3.0 {} // Noncompliant
    while y < f64::MAX { y += 1.0; } // Noncompliant
    while y.abs() < 3.0 { y += 1.0; } // Noncompliant
    while -y < 3.0 { y += 1.0; } // Noncompliant
    while (y) < 3.0 { y += 1.0; } // Noncompliant
    while (y < limit) { y += 1.0; } // Noncompliant
    while y != f64::from(k) { y += 1.0; } // Noncompliant
    while y > 2.0 * PI { y -= 1.0; } // Noncompliant
    let mut w = 0.0f32;
    while w < LIMIT { w += 1.0; } // Noncompliant
}

fn not_floats(n: i32, a: f64) {
    let mut i = 0;
    while i < n { i += 1; }
    let mut y = 0.0;
    while y < 3.0 && i < 4 { y += 1.0; }
    while let Some(v) = next() {}
    while m.value < 3.0 {}
    while compute() < 3.0 {}
    while y.to_bits() < 3 {}
    while unknown < 1.0 {}
    while (i as usize) < COUNT {}
    while y < OTHER {}
}
"#,
        );
    }
}
