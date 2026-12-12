//! Calls to `std::mem::transmute` should not be evaluated eagerly (`clippy::eager_transmute`).
//!
//! `cond.then_some(transmute(x))` (the transmute possibly in `unsafe` blocks) where `cond`
//! checks `x` (`x < 4`, `x != 0 && x < 9`, `(1..4).contains(&x)`) and `x` is a local (or a field
//! or an index of one): the transmute runs even when the check fails, which is undefined
//! behavior when the target type has invalid values. Reported when `x` is an integer or a float
//! and the target type has a niche: `bool`, `char`, `NonZero*`, references, `Box`, `NonNull`,
//! function pointers, or an enum of the file.
use crate::helpers_unsafe::{Ty, expected_ty, local_enum, transmute, value_user};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

/// `x`, `x.field`, `x[i]`, `x.0.y` with `x` a local binding.
fn is_local_with_projections(ctx: &Ctx<'_>, e: Nd<'_>) -> bool {
    let e = strip_parens(e);
    match e.kind() {
        "identifier" => scope::binding_of(ctx, e).is_some(),
        "field_expression" => e.child_by_field_name("value").is_some_and(|v| is_local_with_projections(ctx, v)),
        "index_expression" => named(e).first().is_some_and(|v| is_local_with_projections(ctx, *v)),
        _ => false,
    }
}

/// Clippy's `binops_with_local`: `e` is (made of binary operations on) the local, or a range's
/// `contains(&local)`.
fn binops_with_local(ctx: &Ctx<'_>, local: Nd<'_>, e: Nd<'_>) -> bool {
    let e = strip_parens(e);
    if let Some((l, r)) = operands(e).filter(|_| e.kind() == "binary_expression") {
        return binops_with_local(ctx, local, l) || binops_with_local(ctx, local, r);
    }
    if let Some(m) = method_call(ctx, e)
        && m.name == "contains"
        && m.args.len() == 1
        && strip_parens(m.receiver).kind() == "range_expression"
    {
        let mut a = strip_parens(m.args[0]);
        while a.kind() == "reference_expression" {
            match a.child_by_field_name("value") {
                Some(v) => a = strip_parens(v),
                None => break,
            }
        }
        return ctx.same_tokens(local, a);
    }
    ctx.same_tokens(local, e)
}

/// A boolean condition: a comparison or a logical operation, or a range's `contains`.
fn is_bool_condition(ctx: &Ctx<'_>, e: Nd<'_>) -> bool {
    let e = strip_parens(e);
    if let Some(op) = binary_op(e) {
        return matches!(op, "==" | "!=" | "<" | "<=" | ">" | ">=" | "&&" | "||");
    }
    method_call(ctx, e).is_some_and(|m| m.name == "contains" && strip_parens(m.receiver).kind() == "range_expression")
}

/// Whether the target type has a niche the source type doesn't cover.
fn has_niche(ctx: &Ctx<'_>, t: &Ty) -> bool {
    match t {
        Ty::Ref { .. } | Ty::FnPtr => true,
        Ty::Named(n, a) => {
            matches!(n.as_str(), "bool" | "char" | "NonNull" | "Box")
                || (n.starts_with("NonZero") && (n != "NonZero" || !a.is_empty()))
                || (a.is_empty() && local_enum(ctx, n).is_some())
        }
        _ => false,
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["call_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let Some(t) = transmute(ctx, node) else { return };
        // Up through `unsafe` blocks and blocks whose value it is, to `then_some`'s argument.
        let Some((p, cur)) = value_user(ctx, node) else { return };
        if p.kind() != "arguments" {
            return;
        }
        let Some(m) = ctx.parent(p).and_then(|c| method_call(ctx, c)) else { return };
        if m.name != "then_some" || m.args.len() != 1 || m.args[0] != cur {
            return;
        }
        if !is_local_with_projections(ctx, t.arg)
            || !is_bool_condition(ctx, m.receiver)
            || !binops_with_local(ctx, strip_parens(t.arg), m.receiver)
        {
            return;
        }
        let from = t.from.filter(|f| f.is_int() || f.is_float());
        let to = t.to.or_else(|| match expected_ty(ctx, m.call) {
            Some(Ty::Named(n, mut a)) if n == "Option" && a.len() == 1 => Some(a.remove(0)),
            _ => None,
        });
        if from.is_some() && to.is_some_and(|to| has_niche(ctx, &to)) {
            ctx.report(node, message("S7443"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn eager_transmute() {
        check(
            "S7443",
            r#"
use std::mem::transmute;
use std::num::NonZero;

#[repr(u8)]
#[derive(Clone, Copy)]
enum Op { A, B, C, D }

struct S { f: u8, a: [u8; 2] }

fn f(x: u8, y: u32, s: S) -> Option<Op> {
    let _: Option<Op> = (x < 4).then_some(unsafe { transmute(x) }); // Noncompliant {{Make sure that this call to `std::mem::transmute` is lazily evaluated.}}
    let _ = (x < 4).then_some(unsafe { transmute::<u8, Op>(x) }); // Noncompliant
    let _: Option<NonZero<u8>> = (x != 0).then_some(unsafe { transmute(x) }); // Noncompliant
    let _: Option<char> = (y < 0xD800).then_some(unsafe { transmute(y) }); // Noncompliant
    let _: Option<bool> = (x <= 1).then_some(unsafe { transmute(x) }); // Noncompliant
    let _ = (s.f < 4).then_some(unsafe { transmute::<u8, Op>(s.f) }); // Noncompliant
    let _ = (s.a[0] < 4).then_some(unsafe { transmute::<u8, Op>(s.a[0]) }); // Noncompliant
    let _: Option<Op> = (x < 4 && x > 0).then_some(unsafe { transmute(x) }); // Noncompliant
    let _: Option<Op> = (0..4).contains(&x).then_some(unsafe { transmute(x) }); // Noncompliant
    let _: Option<Op> = unsafe { (x < 4).then_some(transmute(x)) }; // Noncompliant
    let _: Option<Op> = (x < 4).then_some(unsafe { { transmute(x) } }); // Noncompliant
    let _: Option<Op> = (x < 4).then_some(unsafe { let _z = 1; transmute(x) }); // Noncompliant
    (x < 4).then_some(unsafe { transmute(x) }) // Noncompliant
}

fn ok(x: u8, y: u32, op: Op) -> Option<u8> {
    // The condition doesn't check the transmuted value.
    let _: Option<Op> = (y < 4).then_some(unsafe { transmute(x) });
    let _: Option<Op> = (!(x >= 4)).then_some(unsafe { transmute(x) });
    // Lazily evaluated.
    let _: Option<Op> = (x < 4).then(|| unsafe { transmute(x) });
    // Not a local.
    let _: Option<Op> = (x < 4).then_some(unsafe { transmute(x + 0) });
    // No niche in the target type, or the source has one.
    let _: Option<i8> = (x < 4).then_some(unsafe { transmute(x) });
    let _: Option<Op> = (x < 4).then_some(unsafe { transmute(op) });
    // A statement, not the value.
    let _ = (x < 4).then_some(unsafe { transmute::<u8, Op>(x); });
    // Target type unknown.
    let _ = (x < 4).then_some(unsafe { transmute(x) });
    (x < 4).then_some(unsafe { transmute(Op::A) })
}
"#,
        );
    }
}
