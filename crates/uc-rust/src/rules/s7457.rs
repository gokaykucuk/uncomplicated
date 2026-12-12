//! Calls to `step_by` that always panic should not be made (Clippy `iterator_step_by_zero`).
//!
//! The receiver must be a known iterator (see `helpers_std::is_iterator`); the step a constant
//! expression equal to 0 (`const` items included).
use crate::helpers_std::{const_int, is_iterator};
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
        if m.name != "step_by" || m.args.len() != 1 || const_int(ctx, m.args[0], true) != Some(0) {
            return;
        }
        if is_iterator(ctx, m.receiver) {
            ctx.report(node, message("S7457"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn step_by_zero() {
        check(
            "S7457",
            r#"
struct My;
impl My {
    fn step_by(self, n: usize) -> Self { self }
}

const Z: usize = 0;

fn f(v: Vec<u8>) {
    let a = (0..10).step_by(0); // Noncompliant {{Correct the step value in this `.step_by(0)` call.}}
    let b = v.iter().step_by(0).count(); // Noncompliant
    let d = v.iter() // Noncompliant
        .step_by(0);
    let e = (0..10).step_by(Z); // Noncompliant
    for i in (0..10).rev().step_by(0) {} // Noncompliant
}

fn ok(v: Vec<u8>, x: Thing, n: usize) {
    let c = My.step_by(0);
    let d = x.step_by(0);
    let e = (0..10).step_by(1);
    let f = (0..10).step_by(n);
}
"#,
        );
    }
}
