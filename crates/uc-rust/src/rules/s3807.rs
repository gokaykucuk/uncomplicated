//! Null pointers should not be passed to functions expecting non-null arguments
//! (`clippy::invalid_null_ptr_usage`, now rustc's `invalid_null_arguments`).
//!
//! `ptr::read`, `ptr::write`, `slice::from_raw_parts`, `ptr::copy`... with a null pointer
//! argument: `ptr::null()`, `ptr::null_mut()` or a zero cast to a pointer, through casts,
//! `.cast()`, `transmute`, blocks and immutable `let` bindings (rustc's `peel_casts`). Functions
//! that accept any pointer for zero-sized types are not reported when the pointee is a ZST.
//! Clippy reported the null argument; that is where the issue goes.
use crate::helpers_unsafe::{
    Ty, args, callee_name, expr_ty, is_zero_literal, is_zst, null_call, sole_tail, std_call, turbofish_tys,
};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

/// Argument positions where null is undefined behavior, and whether ZST pointees are fine.
fn null_args(path: &str) -> Option<(&'static [usize], bool)> {
    Some(match path {
        "ptr::read"
        | "ptr::read_unaligned"
        | "ptr::read_volatile"
        | "ptr::replace"
        | "ptr::write"
        | "ptr::write_bytes"
        | "ptr::write_unaligned"
        | "ptr::write_volatile" => (&[0], true),
        "slice::from_raw_parts" | "slice::from_raw_parts_mut" => (&[0], false),
        "ptr::copy" | "ptr::copy_nonoverlapping" | "ptr::swap" | "ptr::swap_nonoverlapping" => (&[0, 1], true),
        _ => return None,
    })
}

/// Peels what rustc's `peel_casts` peels: parentheses, blocks with only a tail, `as` casts,
/// `.cast()`/`.cast_mut()`/`.cast_const()`, `transmute(x)` and immutable bindings' initializers.
fn peel<'t>(ctx: &Ctx<'t>, mut e: Nd<'t>) -> Nd<'t> {
    for _ in 0..16 {
        e = strip_parens(e);
        if let Some(t) = sole_tail(e) {
            e = t;
            continue;
        }
        if e.kind() == "type_cast_expression"
            && let Some(v) = e.child_by_field_name("value")
        {
            e = v;
            continue;
        }
        if let Some(m) = method_call(ctx, e)
            && matches!(m.name, "cast" | "cast_mut" | "cast_const")
            && m.args.is_empty()
        {
            e = m.receiver;
            continue;
        }
        if e.kind() == "call_expression" && std_call(ctx, e).as_deref() == Some("mem::transmute") {
            let a = args(e);
            if a.len() == 1 {
                e = a[0];
                continue;
            }
        }
        if e.kind() == "identifier"
            && let Some(b) = scope::binding_of(ctx, e)
            && b.kind == scope::BindingKind::Let
            && !b.mutable
            && let Some(init) = b.init
        {
            e = init;
            continue;
        }
        break;
    }
    e
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["call_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        if !callee_name(ctx, node).is_some_and(|n| {
            matches!(
                n,
                "read"
                    | "read_unaligned"
                    | "read_volatile"
                    | "replace"
                    | "write"
                    | "write_bytes"
                    | "write_unaligned"
                    | "write_volatile"
                    | "from_raw_parts"
                    | "from_raw_parts_mut"
                    | "copy"
                    | "copy_nonoverlapping"
                    | "swap"
                    | "swap_nonoverlapping"
            )
        }) {
            return;
        }
        let Some(path) = std_call(ctx, node) else { return };
        let Some((indices, zst_ok)) = null_args(&path) else { return };
        let a = args(node);
        let fn_pointee = turbofish_tys(ctx, node).into_iter().next();
        for &i in indices {
            let Some(&arg) = a.get(i) else { continue };
            let src = peel(ctx, arg);
            if null_call(ctx, src).is_none() && !is_zero_literal(ctx, src) {
                continue;
            }
            // The pointee: the function's type argument, or what the argument's type says.
            let pointee = fn_pointee.clone().or_else(|| match expr_ty(ctx, arg) {
                Some(Ty::Ptr { inner, .. }) => Some(*inner),
                _ => None,
            });
            if zst_ok && pointee.is_some_and(|t| is_zst(ctx, &t)) {
                break;
            }
            ctx.report(arg, message("S3807"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn null_arguments() {
        check(
            "S3807",
            r#"
use std::ptr;
use std::ptr::null_mut;
use std::slice;
const NULL: *const u8 = ptr::null();

fn f(x: u8, p: *const u8) {
    unsafe {
        let _: u8 = ptr::read(ptr::null()); // Noncompliant {{Use `NonNull::dangling().as_ptr()` instead of `ptr::null()` to prevent undefined behavior.}}
        let _: u8 = ptr::read_unaligned(ptr::null::<u8>()); // Noncompliant
        let _: u8 = ptr::read_volatile(ptr::null::<u8>()); // Noncompliant
        ptr::write(null_mut::<u8>(), 1); // Noncompliant
        ptr::write_bytes(ptr::null_mut::<u8>(), 0, 1); // Noncompliant
        let _ = ptr::replace(ptr::null_mut::<u8>(), 1); // Noncompliant
        let _: &[u8] = slice::from_raw_parts(ptr::null(), 0); // Noncompliant
        let _: &mut [u8] = std::slice::from_raw_parts_mut(ptr::null_mut(), 0); // Noncompliant
        ptr::copy::<u8>(ptr::null(), ptr::null_mut(), 0); // Noncompliant 2
        ptr::swap_nonoverlapping::<u8>(&mut 1, ptr::null_mut(), 0); // Noncompliant
        core::ptr::copy_nonoverlapping::<u8>(&x, ptr::null_mut(), 0); // Noncompliant

        // Through casts, blocks, transmutes and immutable bindings.
        let _: u8 = ptr::read(0 as *const u8); // Noncompliant
        let _: u8 = ptr::read(ptr::null::<i8>() as *const u8); // Noncompliant
        let _: u8 = ptr::read(ptr::null::<i8>().cast()); // Noncompliant
        let _: u8 = ptr::read({ ptr::null() }); // Noncompliant
        let _: u8 = ptr::read(std::mem::transmute::<usize, *const u8>(0)); // Noncompliant
        let q = ptr::null::<u8>();
        let _: u8 = ptr::read(q); // Noncompliant
        let _: u8 = ptr::read(
            ptr::null(), // Noncompliant
        );
    }
}

fn ok(x: u8, p: *const u8) {
    unsafe {
        let _: u8 = ptr::read(p);
        let _: u8 = ptr::read(&x);
        ptr::copy_nonoverlapping::<u8>(&x, &mut 0, 1);
        // A mutable binding may have been reassigned.
        let mut q = ptr::null::<u8>();
        q = p;
        let _: u8 = ptr::read(q);
        // Zero-sized pointees may be null for reads and writes, not for slices.
        let _: () = ptr::read(ptr::null::<()>());
        ptr::write(ptr::null_mut::<()>(), ());
        let _: &[()] = slice::from_raw_parts(ptr::null::<()>(), 0); // Noncompliant
        // Not in the list.
        let _: u8 = ptr::null::<u8>().read();
        let _ = ptr::slice_from_raw_parts(ptr::null::<u8>(), 0);
        let _: Option<&u8> = ptr::null::<u8>().as_ref();
        let _: u8 = ptr::read(1 as *const u8);
    }
}
"#,
        );
    }
}
