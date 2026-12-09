//! Avoid resizing a vector to zero using `vec.resize(0, value)` (Clippy `vec_resize_to_zero`).
//!
//! `v.resize(0, <integer literal>)` on a known `Vec` (typed binding or parameter, constructor,
//! field of a struct declared in the file): the arguments are probably swapped.
use crate::helpers_std::{Std, expr_std};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["call_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let Some(m) = method_call(ctx, node) else { return };
        if m.name != "resize" || m.args.len() != 2 {
            return;
        }
        // Clippy matches literals only: `0` (any suffix) and an integer literal.
        let (count, value) = (m.args[0], m.args[1]);
        if count.kind() != "integer_literal" || int_value(ctx, count) != Some(0) || value.kind() != "integer_literal" {
            return;
        }
        // A receiver from a macro (`vec![..].resize(..)`) is skipped by Clippy.
        if strip_parens(m.receiver).kind() == "macro_invocation" {
            return;
        }
        if expr_std(ctx, m.receiver).is_some_and(|t| t.std == Std::Vec) {
            ctx.report(node, message("S7200"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn resize_to_zero() {
        check(
            "S7200",
            r#"
struct My;
impl My {
    fn resize(&mut self, n: usize, c: u8) {}
}

struct Buf {
    data: Vec<u8>,
}

impl Buf {
    fn reset(&mut self) {
        self.data.resize(0, 0); // Noncompliant
    }
}

fn f(mut v: Vec<u8>, w: &mut Vec<i32>, mut m: My, mut vd: std::collections::VecDeque<u8>) {
    v.resize(0, 5); // Noncompliant {{Replace `Vec::resize(0, value)` with `Vec::clear()`, or swap the `Vec::resize` arguments.}}
    w.resize(0, 0); // Noncompliant
    v.resize(0, 5u8); // Noncompliant
    let mut x = Vec::new();
    x.resize(0usize, 1); // Noncompliant
}

fn ok(mut v: Vec<u8>, mut m: My, mut vd: std::collections::VecDeque<u8>, y: Thing) {
    m.resize(0, 5);
    vd.resize(0, 5);
    y.resize(0, 5);
    let x = 5;
    v.resize(0, x);
    const Z: usize = 0;
    v.resize(Z, 5);
    v.resize(5, 0);
    vec![1, 2].resize(0, 5);
    let mut s = vec![String::new()];
    s.resize(0, String::new());
    v.resize(0, -1i8 as u8);
}
"#,
        );
    }
}
