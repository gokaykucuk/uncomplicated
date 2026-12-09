//! The return value of `next` should not be looped over (Clippy `iter_next_loop`).
//!
//! `for x in it.next()` iterates over an `Option`; reported when `it` is a known iterator (see
//! `helpers_std::is_iterator`).
use crate::helpers_std::is_iterator;
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["for_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let Some(value) = node.child_by_field_name("value") else { return };
        let value = strip_parens(value);
        let Some(m) = method_call(ctx, value) else { return };
        if m.name == "next" && m.args.is_empty() && m.turbofish.is_none() && is_iterator(ctx, m.receiver) {
            ctx.report(value, message("S7455"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn next_loop() {
        check(
            "S7455",
            r#"
struct My;
impl My {
    fn next(&mut self) -> Option<u8> { None }
}

fn f(v: Vec<u8>, mut it: std::slice::Iter<u8>, s: &str) {
    for x in v.iter().next() {} // Noncompliant {{Remove or replace the loop over the result of this `next()` call.}}
    let mut i = v.iter();
    for x in i.next() {} // Noncompliant
    for x in it.next() {} // Noncompliant
    for x in (0..10).next() {} // Noncompliant
    for x in i.by_ref().next() {} // Noncompliant
    for c in s.chars().next() {} // Noncompliant
}

fn ok(v: Vec<u8>, x: Thing) {
    let mut m = My;
    for x in m.next() {}
    for x in x.next() {}
    for x in v.iter() {}
    while let Some(x) = v.iter().next() {}
}
"#,
        );
    }
}
