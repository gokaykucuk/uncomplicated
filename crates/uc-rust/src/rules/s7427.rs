//! Null pointers should not be transmuted (`clippy::transmuting_null`).
//!
//! `transmute` to a reference of a known null pointer: `ptr::null()`, a zero cast to a pointer
//! (`0 as *const T`, `usize::MIN as *const T`), `ptr::without_provenance(0)`, a `const` of the
//! file holding a null pointer, inside blocks and `const` blocks. Like Clippy, `ptr::null_mut()`
//! and bindings are not followed. The target type must be readable (turbofish, `let` type,
//! return type).
use crate::helpers_unsafe::{Ty, args, const_zero_int, null_call, null_ptr_const, sole_tail, std_call, transmute};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

fn known_null(ctx: &Ctx<'_>, arg: Nd<'_>, depth: u32) -> bool {
    let arg = strip_parens(arg);
    if depth > 4 {
        return false;
    }
    if arg.kind() == "identifier" {
        return null_ptr_const(ctx, arg);
    }
    if arg.kind() == "type_cast_expression" {
        return arg.child_by_field_name("value").is_some_and(|v| const_zero_int(ctx, v, 0));
    }
    if arg.kind() == "call_expression" {
        if null_call(ctx, arg) == Some(false) {
            return true;
        }
        let a = args(arg);
        return a.len() == 1
            && matches!(
                std_call(ctx, arg).as_deref(),
                Some("ptr::without_provenance" | "ptr::without_provenance_mut")
            )
            && const_zero_int(ctx, a[0], 0);
    }
    sole_tail(arg).is_some_and(|t| known_null(ctx, t, depth + 1))
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["call_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let Some(t) = transmute(ctx, node) else { return };
        if matches!(t.to, Some(Ty::Ref { .. })) && known_null(ctx, t.arg, 0) {
            ctx.report(node, message("S7427"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn transmuting_null() {
        check(
            "S7427",
            r#"
use std::mem::transmute;
use std::ptr;

const NULL_U8: *const u8 = ptr::null();
const ZERO: usize = 0;
const ONE: *const u8 = 1 as *const u8;

fn f() -> &'static u8 {
    unsafe {
        let _: &u8 = transmute(ptr::null::<u8>()); // Noncompliant {{Use `Option` to represent a nullable reference}}
        let _ = transmute::<*const u8, &u8>(0 as *const u8); // Noncompliant
        let _: &u8 = transmute(NULL_U8); // Noncompliant
        let _: &u64 = transmute({ 0 as *const u64 }); // Noncompliant
        let _: &u64 = transmute(const { u64::MIN as *const u64 }); // Noncompliant
        let _: &u8 = transmute(ptr::without_provenance::<u8>(0)); // Noncompliant
        let _: &u8 = transmute(ZERO as *const u8); // Noncompliant
        let _: &mut u8 = unsafe { transmute(ptr::null::<u8>()) }; // Noncompliant
        transmute(ptr::null::<u8>()) // Noncompliant
    }
}

fn ok(p: *const u8) {
    unsafe {
        let _: &u8 = transmute(p);
        let _: &u8 = transmute(ONE);
        let _: &u8 = transmute(1 as *const u8);
        // Clippy only knows `ptr::null`, casts of zero and constants.
        let _: &mut u8 = transmute(ptr::null_mut::<u8>());
        let _: &u8 = transmute(0usize);
        let _: &u8 = transmute(ptr::null::<u8>() as *const u8);
        let q = ptr::null::<u8>();
        let _: &u8 = transmute(q);
        // Not to a reference.
        let _: *const u8 = transmute(ptr::null::<u8>());
        let _: Option<&u8> = transmute(ptr::null::<u8>());
        let _ = transmute(ptr::null::<u8>());
    }
}
"#,
        );
    }
}
