//! Pointer arithmetic should not be performed on zero-sized types (`clippy::zst_offset`).
//!
//! `add`, `sub`, `wrapping_add`, `wrapping_sub`, `offset` and `wrapping_offset` on a raw pointer
//! (or `NonNull`) whose pointee is zero-sized: `()`, `[T; 0]`, `PhantomData`, or a unit struct of
//! the file. The receiver's type must be spelled out: a typed binding, a cast,
//! `ptr::null::<()>()`...
use crate::helpers_unsafe::{Ty, expr_ty, is_zst, method_name};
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
        if !matches!(
            method_name(ctx, node),
            Some("add" | "sub" | "wrapping_add" | "wrapping_sub" | "offset" | "wrapping_offset")
        ) {
            return;
        }
        let Some(m) = method_call(ctx, node) else { return };
        if m.args.len() != 1 {
            return;
        }
        let pointee = match expr_ty(ctx, m.receiver) {
            Some(Ty::Ptr { inner, .. }) => *inner,
            Some(Ty::Named(n, mut a)) if n == "NonNull" && a.len() == 1 => a.remove(0),
            _ => return,
        };
        if is_zst(ctx, &pointee) {
            ctx.report(node, message("S7412"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn zst_offset() {
        check(
            "S7412",
            r#"
use std::marker::PhantomData;
use std::ptr::{self, NonNull};

struct Unit;
struct Empty {}
struct Sized8(u64);

fn f(p: *const (), q: *mut Unit, r: NonNull<()>, s: *const u8, e: *const Empty, z: *const PhantomData<u8>) {
    unsafe {
        let _ = p.offset(1); // Noncompliant {{Remove the use of `offset` or `wrapping_add`/`wrapping_sub` on pointers to zero-sized types.}}
        let _ = p.add(1); // Noncompliant
        let _ = q.wrapping_add(1); // Noncompliant
        let _ = q.wrapping_sub(1); // Noncompliant
        let _ = p.sub(1); // Noncompliant
        let _ = p.wrapping_offset(1); // Noncompliant
        let _ = r.add(1); // Noncompliant
        let _ = e.add(1); // Noncompliant
        let _ = z.add(1); // Noncompliant
        let _ = (s as *const ()).add(1); // Noncompliant
        let _ = ptr::null::<()>().add(1); // Noncompliant
        let _ = (s as *const [u8; 0]).add(1); // Noncompliant
        let t: *const () = s.cast();
        let _ = t
            .add(1); // Noncompliant@-1
    }
}

fn ok<T>(s: *const u8, g: *const T, w: *const Sized8, n: u32, v: Vec<()>) {
    unsafe {
        let _ = s.add(1);
        let _ = g.add(1);
        let _ = w.add(1);
        let _ = n.wrapping_add(1);
        let _ = (s as *const ()).byte_add(1);
        let _ = v.as_ptr().add(1); // Noncompliant
        let _ = (s as *const ()).add(1, 2);
    }
}
"#,
        );
    }
}
