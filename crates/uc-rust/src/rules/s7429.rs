//! Null function pointers should not be created through `transmute`
//! (`clippy::transmute_null_to_fn`).
//!
//! `transmute` to a function pointer type of a known null: `ptr::null()`, the literal `0`, or a
//! `const` of the file holding a null pointer, through `as` casts. Like Clippy, `ptr::null_mut()`
//! and bindings are not followed. The target type must be readable (turbofish, `let` type,
//! return type).
use crate::helpers_unsafe::{Ty, is_zero_literal, null_call, null_ptr_const, transmute};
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
        if !matches!(t.to, Some(Ty::FnPtr)) {
            return;
        }
        let mut arg = strip_parens(t.arg);
        while arg.kind() == "type_cast_expression" {
            let Some(v) = arg.child_by_field_name("value") else { return };
            arg = strip_parens(v);
        }
        if null_call(ctx, arg) == Some(false) || is_zero_literal(ctx, arg) || null_ptr_const(ctx, arg) {
            ctx.report(node, message("S7429"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn transmute_null_to_fn() {
        check(
            "S7429",
            r#"
use std::mem::transmute;
use std::ptr;

const NULL: *const u8 = ptr::null();
const ZERO: usize = 0;

fn f() -> fn() {
    unsafe {
        let _: fn() = transmute(ptr::null::<()>()); // Noncompliant {{Use `Option<fn()>` to safely represent a nullable function pointer.}}
        let _ = transmute::<*const (), fn()>(ptr::null()); // Noncompliant
        let _: fn() = transmute(0 as *const ()); // Noncompliant
        let _: fn() = transmute(0usize); // Noncompliant
        let _: fn() = transmute(NULL); // Noncompliant
        let _: fn() = transmute(ptr::null::<()>() as *const u8); // Noncompliant
        let _: unsafe extern "C" fn(i32) -> i32 = transmute(0usize); // Noncompliant
        transmute(0usize) // Noncompliant
    }
}

fn ok(p: *const ()) {
    unsafe {
        let _: fn() = transmute(p);
        let _: fn() = transmute(1usize);
        // Clippy only knows `ptr::null`, zero and constant null pointers.
        let _: fn() = transmute(ptr::null_mut::<()>());
        let _: fn() = transmute(ZERO);
        // Not to a function pointer.
        let _: Option<fn()> = transmute(0usize);
        let _: *const u8 = transmute(0usize);
        let _: Box<dyn Fn()> = transmute([0usize; 2]);
    }
}
"#,
        );
    }
}
