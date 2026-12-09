//! Comparisons with overlapping ranges that are always false should not be made (Clippy
//! `impossible_comparisons`).
//!
//! `x <= 400 && x > 500`: two comparisons of the same side-effect-free expression against
//! constants (literals, `T::MAX`, `const` items of the file) in opposite directions whose
//! ranges don't overlap.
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
        if const_comparisons(ctx, node) == Some(ConstCmp::Impossible) {
            ctx.report(node, message("S7439"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn impossible() {
        check(
            "S7439",
            r#"
const LO: i32 = 10;
const HI: i32 = 20;

fn f(x: u32, y: i32, c: char, s: &str, f: f64) {
    let _ = x <= 400 && x > 500; // Noncompliant {{Refactor or remove this comparison that always evaluates to false.}}
    let _ = x > 42 && x < 42; // Noncompliant
    let _ = x >= 42 && x < 42; // Noncompliant
    let _ = x < 0 && x > 5; // Noncompliant
    let _ = 400 >= x && x > 500; // Noncompliant
    let _ = y < LO && y > HI; // Noncompliant
    let _ = c < 'a' && c > 'z'; // Noncompliant
    let _ = s < "a" && s > "b"; // Noncompliant
    let _ = f > 2.0 && f < 1.5; // Noncompliant
    let _ = y < -5 && y > -1; // Noncompliant

    let _ = x >= 42 && x <= 42;
    let _ = x > 10 && x < 20;
    let _ = y > LO && y < HI;
    let _ = x <= 400 && x < 500;
    let _ = x < 1 || x > 2;
    let _ = x < 1 && z > 2;
    let _ = g(x) < 1 && g(x) > 2;
    let _ = x == 1 && x != 1;
}
"#,
        );
    }
}
