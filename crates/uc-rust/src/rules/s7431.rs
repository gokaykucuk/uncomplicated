//! `size_of::<T>` should not be used to count elements of type `T`
//! (`clippy::size_of_in_element_count`).
//!
//! The count argument (the last one) of `ptr::copy`, `ptr::copy_nonoverlapping`,
//! `ptr::swap_nonoverlapping`, `slice::from_raw_parts(_mut)`, `ptr::slice_from_raw_parts(_mut)`,
//! or of the raw pointer methods `copy_to`, `copy_from`, `copy_*_nonoverlapping`, `add`, `sub`,
//! `offset` and their `wrapping_` forms, is a count of bytes: `size_of::<T>()` (or
//! `size_of_val`) multiplied, divided (as the dividend) or cast, where `T` is the pointee type.
//! The pointee must be readable (turbofish, typed pointer, cast, `as_ptr()` on a typed slice);
//! `u8` pointees are fine.
use crate::helpers_unsafe::{Ty, args, callee_name, expr_ty, method_name, std_call, turbofish_tys};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

const FUNCTIONS: &[&str] = &[
    "ptr::copy",
    "ptr::copy_nonoverlapping",
    "ptr::slice_from_raw_parts",
    "ptr::slice_from_raw_parts_mut",
    "ptr::swap_nonoverlapping",
    "slice::from_raw_parts",
    "slice::from_raw_parts_mut",
];

const METHODS: &[&str] = &[
    "copy_to",
    "copy_from",
    "copy_to_nonoverlapping",
    "copy_from_nonoverlapping",
    "add",
    "wrapping_add",
    "sub",
    "wrapping_sub",
    "offset",
    "wrapping_offset",
];

/// The count argument (the last one) of a call taking an element count.
fn count_arg<'t>(ctx: &Ctx<'t>, call: Nd<'t>) -> Option<Nd<'t>> {
    if let Some(name) = method_name(ctx, call) {
        return if METHODS.contains(&name) { args(call).last().copied() } else { None };
    }
    let name = callee_name(ctx, call)?;
    FUNCTIONS.iter().any(|f| f.rsplit("::").next() == Some(name)).then(|| args(call).last().copied())?
}

/// The pointee type of a call taking an element count: the raw pointer receiver's, or the
/// function's type argument (written, or the first argument's pointee).
fn pointee(ctx: &Ctx<'_>, call: Nd<'_>) -> Option<Ty> {
    if let Some(m) = method_call(ctx, call) {
        return match expr_ty(ctx, m.receiver)? {
            Ty::Ptr { inner, .. } => Some(*inner),
            _ => None,
        };
    }
    if !FUNCTIONS.contains(&std_call(ctx, call)?.as_str()) {
        return None;
    }
    match turbofish_tys(ctx, call).into_iter().next().filter(Ty::is_known) {
        Some(t) => Some(t),
        None => match expr_ty(ctx, *args(call).first()?)? {
            Ty::Ptr { inner, .. } => Some(*inner),
            _ => None,
        },
    }
}

/// The `T` of a `size_of::<T>()` or `size_of_val(&t)` found through `*`, `/` (dividend) and
/// casts in a count expression.
fn size_of_ty(ctx: &Ctx<'_>, e: Nd<'_>, inverted: bool) -> Option<Ty> {
    let e = strip_parens(e);
    match e.kind() {
        "call_expression" if !inverted => match std_call(ctx, e)?.as_str() {
            "mem::size_of" => turbofish_tys(ctx, e).into_iter().next(),
            "mem::size_of_val" => {
                if let Some(t) = turbofish_tys(ctx, e).into_iter().next() {
                    return Some(t);
                }
                expr_ty(ctx, *args(e).first()?)?.deref().cloned()
            }
            _ => None,
        },
        "binary_expression" => {
            let (l, r) = operands(e)?;
            match binary_op(e)? {
                "*" => size_of_ty(ctx, l, inverted).or_else(|| size_of_ty(ctx, r, inverted)),
                "/" => size_of_ty(ctx, l, inverted).or_else(|| size_of_ty(ctx, r, !inverted)),
                _ => None,
            }
        }
        "type_cast_expression" => size_of_ty(ctx, e.child_by_field_name("value")?, inverted),
        _ => None,
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["call_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let Some(count) = count_arg(ctx, node) else { return };
        let Some(size_of) = size_of_ty(ctx, count, false) else { return };
        let Some(pointee) = pointee(ctx, node) else { return };
        if pointee.is_known() && pointee.name() != Some("u8") && size_of == pointee {
            ctx.report(count, message("S7431"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn size_of_in_element_count() {
        check(
            "S7431",
            r#"
use std::mem::{self, size_of, size_of_val};
use std::ptr;

fn f<T>(src: &[u16], dst: &mut [u16], n: usize, p: *const u32, q: *mut u32, g: *const T, v: &Vec<T>) {
    unsafe {
        ptr::copy_nonoverlapping(src.as_ptr(), dst.as_mut_ptr(), n * size_of::<u16>()); // Noncompliant {{Use the element count directly instead of `size_of::<T>`.}}
        ptr::copy(src.as_ptr(), dst.as_mut_ptr(), size_of::<u16>() * n); // Noncompliant
        ptr::copy_nonoverlapping(p, q, size_of::<u32>()); // Noncompliant
        let _ = std::slice::from_raw_parts(p, n * mem::size_of::<u32>()); // Noncompliant
        let _ = p.add(size_of::<u32>()); // Noncompliant
        let _ = p.offset((size_of::<u32>() * n) as isize); // Noncompliant
        q.copy_from(p, n * size_of::<u32>()); // Noncompliant
        let _ = std::slice::from_raw_parts(p, size_of::<u32>() / n); // Noncompliant
        let _ = std::slice::from_raw_parts(p, size_of_val(&*p) * n); // Noncompliant
        let _ = std::slice::from_raw_parts(p as *const u16, n * size_of::<u16>()); // Noncompliant
        ptr::swap_nonoverlapping(q, q, size_of::<u32>()); // Noncompliant
        let _ = ptr::slice_from_raw_parts(p, size_of::<u32>() * n); // Noncompliant
        let _ = p.wrapping_add(n * size_of::<u32>()); // Noncompliant
        ptr::copy_nonoverlapping::<u32>(p, q, n * size_of::<u32>()); // Noncompliant
        let _ = std::slice::from_raw_parts::<u32>(p, (n * size_of::<u32>()) as usize); // Noncompliant
        let _ = std::slice::from_raw_parts(g, n * size_of::<T>()); // Noncompliant
        ptr::copy_nonoverlapping(v.as_ptr(), g as *mut T, v.len() * mem::size_of::<T>()); // Noncompliant
    }
}

fn ok<T>(src: &[u16], n: usize, p: *const u32, b: *const u8, x: *const T, q: *mut u16) {
    unsafe {
        // Bytes for byte pointers are fine.
        let _ = std::slice::from_raw_parts(b, n * mem::size_of::<u8>());
        let _ = std::slice::from_raw_parts(src.as_ptr() as *const u8, src.len() * size_of::<u16>());
        // Divisor, sum, other type.
        let _ = std::slice::from_raw_parts(p, n / size_of::<u32>());
        let _ = std::slice::from_raw_parts(p, n + size_of::<u32>());
        ptr::copy_nonoverlapping(src.as_ptr(), q, n * size_of::<u32>());
        let _ = x.add(n * size_of::<u32>());
        // Pointee unknown.
        let _ = std::slice::from_raw_parts(get(), n * size_of::<u32>());
        let _ = other.add(size_of::<u32>());
        let _ = (n * size_of::<u32>()).wrapping_add(size_of::<u32>());
    }
}
"#,
        );
    }
}
