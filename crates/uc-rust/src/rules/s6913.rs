//! Clamping values with `cmp::min` and `cmp::max` should use correct ranges (Clippy `min_max`).
//!
//! `min(0, max(100, x))` and `x.max(100).min(0)` always give `0`: an outer `min` whose constant
//! is not above the inner `max`'s constant (or an outer `max` not below the inner `min`'s).
//! Calls are `std::cmp::min`/`max` (resolved through `use`) or `min`/`max` methods whose constant
//! is a number; constants are literals, `T::MAX`/`T::MIN` and `const` items of the file.
use std::cmp::Ordering;

use crate::helpers_cmp::{Const, Konst, eval_const, maybe_const};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

#[derive(Clone, Copy, PartialEq)]
enum MinMax {
    Min,
    Max,
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["call_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let Some((outer, outer_c, inner_expr)) = min_max(ctx, node) else { return };
        let Some((inner, inner_c, _)) = min_max(ctx, strip_parens(inner_expr)) else { return };
        if outer == inner {
            return;
        }
        let Some(ord) = outer_c.val.partial_cmp(&inner_c.val) else { return };
        let constant = match outer {
            MinMax::Max => ord != Ordering::Less,
            MinMax::Min => ord != Ordering::Greater,
        };
        if constant {
            ctx.report(node, message("S6913"));
        }
    }
}

/// A `min`/`max` call with exactly one constant operand: (which, constant, other operand).
fn min_max<'t>(ctx: &Ctx<'t>, e: Nd<'t>) -> Option<(MinMax, Konst, Nd<'t>)> {
    let which = |name: &str| match name {
        "min" => Some(MinMax::Min),
        "max" => Some(MinMax::Max),
        _ => None,
    };
    let (m, first, second, method) = if let Some(mc) = method_call(ctx, e) {
        let [arg] = mc.args.as_slice() else { return None };
        (which(mc.name)?, mc.receiver, *arg, true)
    } else {
        let path = call_path(ctx, e)?;
        let m = if is_std(&path, "cmp::min") {
            MinMax::Min
        } else if is_std(&path, "cmp::max") {
            MinMax::Max
        } else {
            return None;
        };
        let args = call_args(e);
        let [a, b] = args.as_slice() else { return None };
        (m, *a, *b, false)
    };
    let (k, other) = match (eval_const(ctx, first), eval_const(ctx, second)) {
        (Some(k), None) => (k, second),
        (None, Some(k)) => (k, first),
        _ => return None,
    };
    // Clippy evaluates more constants than we do: the other operand must clearly be a variable.
    // Methods are only `Ord::min`/`max` or the float ones: a numeric constant tells.
    if maybe_const(ctx, other) || (method && !matches!(k.val, Const::Int(_) | Const::Float(_))) {
        return None;
    }
    Some((m, k, other))
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn min_max() {
        check(
            "S6913",
            r#"
use std::cmp::{max, min};
use std::cmp;

const LO: i32 = 0;
const HI: i32 = 100;

fn f(x: i32, f: f64) {
    let _ = min(0, max(100, x)); // Noncompliant {{Correct the order of min and max functions to avoid unintended constant results.}}
    let _ = max(100, min(0, x)); // Noncompliant
    let _ = x.max(100).min(0); // Noncompliant
    let _ = x.min(0).max(100); // Noncompliant
    let _ = std::cmp::min(0, std::cmp::max(100, x)); // Noncompliant
    let _ = cmp::max(100, cmp::min(0, x)); // Noncompliant
    let _ = f.max(1.0).min(0.0); // Noncompliant
    let _ = min(max(100, x), 0); // Noncompliant
    let _ = min(0, max(x, 100)); // Noncompliant
    let _ = min(5, max(5, x)); // Noncompliant
    let _ = 0.min(x.max(100)); // Noncompliant
    let _ = max(i32::MAX, min(0, x)); // Noncompliant
    let _ = x.max(100).min(-5); // Noncompliant
    let _ = min(0, x.max(100)); // Noncompliant
    let _ = (x.max(100)).min(0); // Noncompliant
    let _ = min(0, max(100, x + 1)); // Noncompliant
    let _ = min(LO, max(HI, x)); // Noncompliant
    let _ = x
        .max(100)
        .min(0); // Noncompliant@-2

    let _ = min(100, max(0, x));
    let _ = x.max(0).min(100);
    let _ = x.clamp(0, 100);
    let _ = min(HI, max(LO, x));
    let _ = min(0, min(100, x));
    let _ = min(0, max(y, x));
    let _ = min(0, max(100, FOO));
    let _ = x.max(y).min(0);
    let _ = s.max("a").min("b");
    let _ = my_min(0, max(100, x));
}
"#,
        );
    }
}
