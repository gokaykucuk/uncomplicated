//! `skip(0)` should not be used on iterators (Clippy `iter_skip_zero`).
//!
//! The receiver must be a known iterator (see `helpers_std::is_iterator`); the argument a
//! constant expression equal to 0 (`const` items are not followed, like Clippy's `eval_local`).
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
        if m.name != "skip" || m.args.len() != 1 || const_int(ctx, m.args[0], false) != Some(0) {
            return;
        }
        if is_iterator(ctx, m.receiver) {
            ctx.report(m.args[0], message("S7456"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn skip_zero() {
        check(
            "S7456",
            r#"
struct My;
impl My {
    fn skip(self, n: usize) -> Self { self }
}

fn f(v: Vec<u8>, it: impl Iterator<Item = u8>, s: &str) {
    let a: Vec<_> = v.iter().skip(0).collect(); // Noncompliant {{Remove `.skip(0)` from the iterator or change it to `.skip(1)` if the intention is to skip the first element.}}
    let b: Vec<_> = (0..10).skip(0).collect(); // Noncompliant
    let d: Vec<_> = it.skip(0).collect(); // Noncompliant
    let e = s.chars().skip(0usize).count(); // Noncompliant
    let f = v.iter().skip(1 - 1).count(); // Noncompliant
    let g = v
        .iter()
        .map(|x| x + 1)
        .skip(0) // Noncompliant
        .count();
    let mut i = v.iter();
    let h = i.skip(0); // Noncompliant
}

const Z: usize = 0;

fn ok(v: Vec<u8>, x: Thing) {
    let c = My.skip(0); // not an iterator
    let d = x.skip(0); // unknown receiver
    let f = v.iter().skip(Z).count(); // constants are not followed
    let h = v.iter().skip(1).count();
    let n = 0;
    let i = v.iter().skip(n).count();
}
"#,
        );
    }
}
