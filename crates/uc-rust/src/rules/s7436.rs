//! Redundant comparisons should be removed (Clippy `redundant_comparisons`).
//!
//! `x <= 400 && x < 500`: two comparisons of the same side-effect-free expression against
//! constants (literals, `T::MAX`, `const` items of the file) in the same direction, so one of
//! them has no effect.
use crate::helpers_cmp::{ConstCmp, const_comparisons};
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
        if const_comparisons(ctx, node) == Some(ConstCmp::Redundant) {
            ctx.report(node, message("S7436"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn redundant() {
        check(
            "S7436",
            r#"
const LO: i32 = 10;
const HI: i32 = 20;

struct T { v: i32 }

fn f(x: i32, f: f64, c: char, s: &str, t: (i32, i32), arr: &[i32], o: &T) {
    let _ = x <= 400 && x < 500; // Noncompliant {{Remove this redundant comparison, or correct the intended comparison logic.}}
    let _ = x < 5 && x < 5; // Noncompliant
    let _ = 5 > x && x < 10; // Noncompliant
    let _ = x > 10 && x > 5; // Noncompliant
    let _ = x > 5 && x > 10; // Noncompliant
    let _ = f < 1.0 && f < 2.0; // Noncompliant
    let _ = c >= 'a' && c >= 'b'; // Noncompliant
    let _ = s < "b" && s < "c"; // Noncompliant
    let _ = t.0 < 1 && t.0 < 2; // Noncompliant
    let _ = arr[0] < 1 && arr[0] < 2; // Noncompliant
    let _ = x + 1 < 1 && x + 1 < 2; // Noncompliant
    let _ = (x < 1) && (x < 2); // Noncompliant
    let _ = x < 1 && x < 2 && y; // Noncompliant
    let _ = x < -1 && x < -2; // Noncompliant
    let _ = x < i32::MAX && x < 5; // Noncompliant
    let _ = -x < 1 && -x < 2; // Noncompliant
    let _ = x as i64 > 1 && x as i64 > 2; // Noncompliant
    let _ = x < LO && x < HI; // Noncompliant
    let _ = o.v >= 3 && o.v > 4; // Noncompliant
    let _ = x
        < 1
        && x < 2; // Noncompliant@-2

    let _ = x <= 5 && x <= 5;
    let _ = x >= 42 && x <= 42;
    let _ = x > 42 && x < 42;
    let _ = x > LO && x < HI;
    let _ = x < 1 || x < 2;
    let _ = arr.len() < 1 && arr.len() < 2;
    let _ = x < y && x < 2;
    let _ = x < 1 && z < 2;
    let _ = 5 < 6 && x < 3;
    let _ = (1 as i32) < 5 && (1 as i32) < 6;
    let _ = x < 5 as i32 && x < 6;
    let _ = x < i32::max_value() && x < 2;
    let _ = FOO < 1 && FOO < 2;
    let _ = x == 1 && x < 2;
    let _ = x < 1 + 1 && x < 3;
    let _ = a && x < 1 && x < 2;
}
"#,
        );
    }
}
