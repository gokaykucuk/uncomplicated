//! Unnecessary mathematical comparisons should not be made (Clippy `absurd_extreme_comparisons`).
//!
//! A comparison with the minimum or maximum value of an integer or `bool` type that is always
//! true, always false, or an equality in disguise: `x < 0` and `x >= 0` on unsigned integers,
//! `x > u8::MAX`, `x <= i32::MAX`. The type comes from the syntax (a typed binding, a suffixed
//! literal, `T::MAX`, a typed `const`); without it the comparison is skipped.
use crate::helpers_cmp::{Const, eval_const, is_int, is_target_sized, is_unsigned, prim_type, prim_type_node};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Extreme {
    Min,
    Max,
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["binary_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let Some(op) = binary_op(node) else { return };
        let Some((l, r)) = operands(node) else { return };
        let (l, r) = (strip_parens(l), strip_parens(r));
        // Normalized to `lhs < rhs` or `lhs <= rhs`.
        let (strict, lhs, rhs) = match op {
            "<" => (true, l, r),
            "<=" => (false, l, r),
            ">" => (true, r, l),
            ">=" => (false, r, l),
            _ => return,
        };
        let Some(ty) = common_type(ctx, l, r) else { return };
        if !(is_int(ty) || ty == "bool") || mixes_target_sized(ctx, l) || mixes_target_sized(ctx, r) {
            return;
        }
        let (lx, rx) = (extreme(ctx, lhs, ty), extreme(ctx, rhs, ty));
        let absurd = if strict {
            // `max < x`, `x < min`: always false.
            lx == Some(Extreme::Max) || rx == Some(Extreme::Min)
        } else {
            // `min <= x`, `x <= max`: always true; `max <= x`, `x <= min`: an equality.
            lx.is_some() || rx.is_some()
        };
        if absurd {
            ctx.report(node, message("S2198"));
        }
    }
}

/// The type both sides of the comparison have, when one of them tells it.
fn common_type(ctx: &Ctx<'_>, l: Nd<'_>, r: Nd<'_>) -> Option<&'static str> {
    let side = |e: Nd<'_>| prim_type(ctx, e).or_else(|| eval_const(ctx, e).and_then(|k| k.ty));
    match (side(l), side(r)) {
        (Some(a), Some(b)) => (a == b).then_some(a),
        (a, b) => a.or(b),
    }
}

/// Clippy doesn't judge casts between pointer-sized and fixed-size integers (`x as u64` with
/// `x: usize`); a cast whose source type isn't known is skipped too.
fn mixes_target_sized(ctx: &Ctx<'_>, e: Nd<'_>) -> bool {
    if e.kind() != "type_cast_expression" {
        return false;
    }
    let to = e.child_by_field_name("type").and_then(|t| prim_type_node(ctx, t));
    let from = e.child_by_field_name("value").and_then(|v| prim_type(ctx, v));
    match (from, to) {
        (Some(f), Some(t)) => is_target_sized(f) != is_target_sized(t),
        _ => true,
    }
}

/// Whether `e` is the minimum or maximum value of `ty`. Like Clippy, a negative literal is not
/// recognized as a signed minimum (only `T::MIN` and constants are).
fn extreme(ctx: &Ctx<'_>, e: Nd<'_>, ty: &str) -> Option<Extreme> {
    let k = eval_const(ctx, e)?;
    if k.ty.is_some_and(|t| t != ty) {
        return None;
    }
    match k.val {
        Const::Bool(b) if ty == "bool" => Some(if b { Extreme::Max } else { Extreme::Min }),
        Const::Int(v) => {
            let (lo, hi) = int_bounds(ty)?;
            if v == lo && (is_unsigned(ty) || k.named) {
                Some(Extreme::Min)
            } else if v >= 0 && v as u128 == hi {
                Some(Extreme::Max)
            } else {
                None
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn extremes() {
        check(
            "S2198",
            r#"
const LIMIT: u8 = 255;
const M8: i8 = -128;

struct S { n: u32, v: Vec<u8> }

impl S {
    fn m(&self) -> bool {
        self.n < 0 // Noncompliant
    }
    fn e(&self) -> bool {
        self.v.len() <= 0 // Noncompliant
    }
}

fn g(t: &S, u: &mut S) {
    let _ = t.n < 0; // Noncompliant
    let _ = u.v.len() < 0; // Noncompliant
}

fn f(x: u32, y: i8, z: u8, b: bool, v: Vec<u8>, w: usize, q: u64, s: &[u8]) {
    let _ = x < 0; // Noncompliant {{Remove the unnecessary comparison or correct the logic to use an appropriate check.}}
    let _ = x <= 0; // Noncompliant
    let _ = 0 > x; // Noncompliant
    let _ = x >= 0; // Noncompliant
    let _ = 0 <= x; // Noncompliant
    let _ = x > u32::MAX; // Noncompliant
    let _ = x <= u32::MAX; // Noncompliant
    let _ = x >= std::u32::MAX; // Noncompliant
    let _ = y < i8::MIN; // Noncompliant
    let _ = y >= 127; // Noncompliant
    let _ = y < M8; // Noncompliant
    let _ = z <= 255; // Noncompliant
    let _ = 255 >= z; // Noncompliant
    let _ = z > LIMIT; // Noncompliant
    let _ = b <= true; // Noncompliant
    let _ = b >= false; // Noncompliant
    let _ = v.len() <= 0; // Noncompliant
    let _ = s.len() < 0; // Noncompliant
    let _ = (x as u64) < 0; // Noncompliant
    let _ = (z as u32) < 0; // Noncompliant
    let _ = 0u32 > x; // Noncompliant
    let _ = x < 0u32; // Noncompliant
    let _ = (x - 1) >= 0; // Noncompliant
    let _ = w <= usize::MAX; // Noncompliant

    let _ = x > 0;
    let _ = x == 0;
    let _ = x != u32::MAX;
    let _ = x < u32::MAX;
    let _ = y <= -128;
    let _ = y > 0;
    let _ = w as u64 <= u64::MAX;
    let _ = q as usize <= usize::MAX;
    let _ = x <= u32::max_value();
    let _ = unknown < 0;
    let _ = unknown.len() < 0;
    let _ = 0.0 <= f;
    let _ = (x as i64) >= 0;
    let n = -1;
    let _ = n >= 0;
    let _ = w <= 4294967295;
}
"#,
        );
    }
}
