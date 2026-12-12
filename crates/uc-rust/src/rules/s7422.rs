//! Unit values should not be hashed (Clippy `unit_hash`).
//!
//! `x.hash(state)` where `x` evidently has type `()`: `()`, a block ending with a statement, a
//! call of a unit function of this file, or a local bound to one of these.
use crate::helpers_loops::{is_unit_value, method_name, reset_index};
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

    fn run_once(&self, _: &Ctx<'_>) {
        reset_index();
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        if method_name(ctx, node) == Some("hash")
            && let Some(m) = method_call(ctx, node)
            && m.args.len() == 1
            && m.turbofish.is_none()
            && is_unit_value(ctx, m.receiver)
        {
            ctx.report(node, message("S7422"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn unit_hash() {
        check(
            "S7422",
            r#"
use std::hash::{Hash, Hasher};
fn foo() {}
fn bar() -> u8 { 1 }

fn f<H: Hasher>(state: &mut H, e: E) {
    ().hash(state); // Noncompliant {{Replace `().hash(_)` with `0_u8.hash(_)` to yield a meaningful hash value.}}
    let x = ();
    x.hash(state); // Noncompliant
    foo().hash(state); // Noncompliant
    { foo(); }.hash(state); // Noncompliant
    match e {
        E::Empty => ().hash(state), // Noncompliant
        E::Value(v) => v.hash(state),
    }
    1u8.hash(state);
    bar().hash(state);
    Hash::hash(&(), state);
    unknown().hash(state);
    ().hash();
}
"#,
        );
    }
}
