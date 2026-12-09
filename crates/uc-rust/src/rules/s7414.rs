//! Avoid transmutes that can never be correct (`clippy::wrong_transmute`).
//!
//! `transmute` from a float or a `char` to a reference or a raw pointer. Both types must be
//! readable: a turbofish, or the argument's type (a literal, a typed binding) and the context's
//! (a `let` type, the function's return type).
use crate::helpers_unsafe::{Ty, transmute};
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
        let Some(t) = transmute(ctx, node) else { return };
        let (Some(from), Some(to)) = (t.from, t.to) else { return };
        if (from.is_float() || from.name() == Some("char")) && matches!(to, Ty::Ref { .. } | Ty::Ptr { .. }) {
            ctx.report(node, message("S7414"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn wrong_transmute() {
        check(
            "S7414",
            r#"
use std::mem::{self, transmute};

fn f(x: f64, c: char) -> *const u8 {
    unsafe {
        let _ = transmute::<f64, *const u8>(1.0); // Noncompliant {{Remove or correct this transmute operation.}}
        let _: *const u8 = transmute(1.0f64); // Noncompliant
        let _ = mem::transmute::<f64, &u32>(1.0); // Noncompliant
        let _: &u64 = transmute(1.0); // Noncompliant
        let _: *mut u8 = transmute(x); // Noncompliant
        let _: *const u32 = std::mem::transmute(c); // Noncompliant
        let _ = transmute::<_, *const u8>(x); // Noncompliant
        let _: &u8 = unsafe { transmute(x) }; // Noncompliant
        transmute(x) // Noncompliant
    }
}

fn ok(x: f64, n: u64, p: *const u8) {
    unsafe {
        let _ = transmute::<u64, *const u8>(1);
        let _: *const u8 = transmute(n);
        let _ = transmute::<char, [u8; 4]>('a');
        let _: u64 = transmute(x);
        let _ = transmute::<*const u8, f64>(p);
        // Types not visible.
        let y = transmute(x);
        g(transmute(x));
    }
}
"#,
        );
    }
}
