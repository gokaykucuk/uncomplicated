//! Raw pointers should not be casted to slices with differently sized elements
//! (`clippy::cast_slice_different_sizes`).
//!
//! A cast (or chain of casts) from `*const [T]` to `*const [U]` (or `*mut`) where `T` and `U`
//! have different, non-zero sizes: the length is not adjusted. The source must be a typed
//! binding, a cast, or `ptr::slice_from_raw_parts` with a readable pointee; element sizes must
//! be known (primitives, pointers, arrays, tuples).
use crate::helpers_unsafe::{Ty, expr_ty, sole_tail, ty, value_user};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

fn peel(e: Nd<'_>) -> Nd<'_> {
    let mut e = strip_parens(e);
    while let Some(t) = sole_tail(e).filter(|_| e.kind() == "block") {
        e = strip_parens(t);
    }
    e
}

/// Element type a chain of casts to raw slice pointers starts from.
fn chain_start(ctx: &Ctx<'_>, e: Nd<'_>, depth: u32) -> Option<Ty> {
    let e = peel(e);
    if e.kind() != "type_cast_expression" || depth > 8 {
        return None;
    }
    ty(ctx, e.child_by_field_name("type")?).raw_slice_elem()?;
    let value = e.child_by_field_name("value")?;
    if let Some(s) = chain_start(ctx, value, depth + 1) {
        return Some(s);
    }
    expr_ty(ctx, value)?.raw_slice_elem().cloned()
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["type_cast_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        // The whole chain is checked from its last cast.
        if value_user(ctx, node).is_some_and(|(p, _)| p.kind() == "type_cast_expression") {
            return;
        }
        let Some(target) = node.child_by_field_name("type").map(|t| ty(ctx, t)) else { return };
        let Some(to) = target.raw_slice_elem() else { return };
        let Some(from) = chain_start(ctx, node, 0) else { return };
        let (Some((from_size, _)), Some((to_size, _))) = (from.layout(), to.layout()) else { return };
        if from_size != to_size && from_size != 0 && to_size != 0 {
            ctx.report(node, message("S7433"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn cast_slice_different_sizes() {
        check(
            "S7433",
            r#"
use std::ptr;

fn f(a: *const [u8], b: *mut [u32], c: &[u8]) {
    let _ = a as *const [u32]; // Noncompliant {{Replace this potentially incorrect cast with a safe alternative.}}
    let _ = b as *mut [u8]; // Noncompliant
    let _ = a as *const [u16] as *const [u32]; // Noncompliant
    let _ = c as *const [u8] as *const [u16]; // Noncompliant
    let _ = ptr::slice_from_raw_parts(a as *const u8, 3) as *const [u64]; // Noncompliant
    let _ = (a as *const [u8]) as *const [u32]; // Noncompliant
    let _ = { a } as *const [u32]; // Noncompliant
    let _ = a as *mut [u32]; // Noncompliant
    let _ = a as *const [(u8, u8)]; // Noncompliant
    let _ = a as *const [u8] as *const [u8; 2] as *const [u16];
}

struct Elem;

fn ok<T>(a: *const [u8], c: &[u8], t: *const [T], p: *const u8) {
    let _ = a as *const [i8];
    let _ = a as *const [()];
    let _ = a as *const u8;
    let _ = a as *const [Elem];
    let _ = t as *const [u8];
    let _ = c as *const [u16];
    let _ = p as *const [u16];
    let _ = a as *const [u16] as *const [u8; 2] as *const [u32];
}
"#,
        );
    }
}
