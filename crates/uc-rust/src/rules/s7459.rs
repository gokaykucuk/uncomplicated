//! `set_len` should not be called on uninitialized vectors (`clippy::uninit_vec`).
//!
//! A statement creating or reserving a `Vec` (`let v = Vec::with_capacity(n)`, `Vec::new()`,
//! `Vec::default()`, `vec![]`, `v = Vec::with_capacity(n)`, `v.reserve(n)`) immediately followed
//! by `v.set_len(len)` (possibly in an `unsafe` block), `len` not `0`. After reserving, element
//! types an uninitialized value is valid for (`MaybeUninit`, zero-sized types) are fine; when the
//! element type isn't written, a reserved existing vector is not reported, nor a new one in a
//! function mentioning `MaybeUninit`. The issue is on the first statement, like Clippy's first
//! span; `set_len` is a secondary location.
use crate::helpers_unsafe::{Ty, expr_ty, method_name, path_type_args, std_call, tail, uninit_valid};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Init {
    /// `Vec::new()`, `Vec::default()`, `vec![]`.
    Empty,
    /// `Vec::with_capacity(n)` or `reserve(n)`.
    Capacity,
}

/// What a `Vec`-creating expression is, and its element type when written.
fn vec_init(ctx: &Ctx<'_>, e: Nd<'_>, declared: Option<&Ty>) -> Option<(Init, Option<Ty>)> {
    let e = strip_parens(e);
    let declared_elem = declared.filter(|t| t.name() == Some("Vec")).and_then(|t| t.args().first().cloned());
    if e.kind() == "macro_invocation" {
        // `vec![]`.
        let empty = named(e).last().is_some_and(|tt| {
            tt.kind() == "token_tree" && ctx.text(*tt).chars().filter(|c| !c.is_whitespace()).count() == 2
        });
        return (empty && macro_name(ctx, e) == Some("vec")).then_some((Init::Empty, declared_elem));
    }
    if e.kind() != "call_expression" {
        return None;
    }
    let init = match std_call(ctx, e)?.as_str() {
        "vec::Vec::new" | "vec::Vec::default" => Init::Empty,
        "vec::Vec::with_capacity" => Init::Capacity,
        "default::Default::default" if declared_elem.is_some() || declared.is_some_and(|t| t.name() == Some("Vec")) => {
            Init::Empty
        }
        _ => return None,
    };
    let elem = path_type_args(ctx, e).into_iter().next().filter(Ty::is_known).or(declared_elem);
    Some((init, elem))
}

/// The `set_len` call of `e` (peeling blocks: `unsafe { v.set_len(n) }`), with its receiver.
fn set_len<'t>(ctx: &Ctx<'t>, mut e: Nd<'t>) -> Option<(Nd<'t>, Nd<'t>)> {
    loop {
        e = strip_parens(e);
        let block = match e.kind() {
            "unsafe_block" => named(e).into_iter().next()?,
            "block" => e,
            _ => break,
        };
        let first = *named(block).first()?;
        e = match first.kind() {
            "expression_statement" => named(first).into_iter().next()?,
            _ if tail(block) == Some(first) => first,
            _ => return None,
        };
    }
    let m = method_call(ctx, e)?;
    if m.name != "set_len" || m.args.len() != 1 || int_value(ctx, m.args[0]) == Some(0) {
        return None;
    }
    Some((e, m.receiver))
}

/// Element type of a `Vec` expression's type, if it's known to be a `Vec`.
fn vec_elem(ctx: &Ctx<'_>, e: Nd<'_>) -> Option<Option<Ty>> {
    let mut t = expr_ty(ctx, e)?;
    while let Ty::Ref { inner, .. } = t {
        t = *inner;
    }
    (t.name() == Some("Vec")).then(|| t.args().first().cloned().filter(Ty::is_known))
}

/// The statement's expression (a statement or the block's tail).
fn stmt_expr(s: Nd<'_>) -> Nd<'_> {
    if s.kind() == "expression_statement" { named(s).into_iter().next().unwrap_or(s) } else { s }
}

/// Checks the statement `first` followed by `second` (whose `set_len` call is `call` on `recv`).
fn check_pair(ctx: &Ctx<'_>, block: Nd<'_>, first: Nd<'_>, second: Nd<'_>, call: Nd<'_>, recv: Nd<'_>) {
    // The vector created or reserved by the first statement, and the same receiver.
    let found = match first.kind() {
        "let_declaration" => {
            let Some(pat) = first.child_by_field_name("pattern") else { return };
            let Some(value) = first.child_by_field_name("value") else { return };
            let declared = first.child_by_field_name("type").map(|t| crate::helpers_unsafe::ty(ctx, t));
            if pat.kind() != "identifier"
                || recv.kind() != "identifier"
                || scope::binding_of(ctx, recv).is_none_or(|b| b.decl != first)
            {
                return;
            }
            vec_init(ctx, value, declared.as_ref()).map(|(i, el)| (i, el, false))
        }
        "expression_statement" => {
            let e = stmt_expr(first);
            if e.kind() == "assignment_expression" {
                let (Some(l), Some(r)) = (e.child_by_field_name("left"), e.child_by_field_name("right")) else {
                    return;
                };
                if !ctx.same_tokens(l, recv) {
                    return;
                }
                vec_init(ctx, r, None).map(|(i, el)| (i, el.or_else(|| vec_elem(ctx, l).flatten()), false))
            } else if let Some(m) = method_call(ctx, e)
                && m.name == "reserve"
                && m.args.len() == 1
                && ctx.same_tokens(m.receiver, recv)
            {
                vec_elem(ctx, m.receiver).map(|el| (Init::Capacity, el, true))
            } else {
                None
            }
        }
        _ => None,
    };
    let Some((init, elem, reserved)) = found else { return };
    if init == Init::Capacity {
        match elem {
            Some(t) => {
                if uninit_valid(ctx, &t, block) != Some(false) {
                    return;
                }
            }
            // An existing vector's element type is declared elsewhere; a new one's may
            // be inferred as `MaybeUninit` from later uses.
            None => {
                if reserved || ctx.enclosing_function(block).is_some_and(|f| ctx.text(f).contains("MaybeUninit")) {
                    return;
                }
            }
        }
    }
    // `#[allow(clippy::uninit_vec)]` may be on the `set_len` statement.
    let at = stmt_expr(second).start_byte();
    if crate::suppress::allows(ctx)
        .iter()
        .any(|a| a.start <= at && at < a.end && crate::lints::allowed_by("S7459", &a.lint))
    {
        return;
    }
    ctx.report_with(first, message("S7459"), [(span(call), None)]);
}

/// The statement before `s` in its block (attributes, comments and empty statements skipped).
fn previous_statement(s: Nd<'_>) -> Option<Nd<'_>> {
    let mut p = s.prev_named_sibling();
    while let Some(n) = p {
        if !matches!(n.kind(), "empty_statement" | "attribute_item" | "line_comment" | "block_comment") {
            return Some(n);
        }
        p = n.prev_named_sibling();
    }
    None
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["call_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        if method_name(ctx, node) != Some("set_len") {
            return;
        }
        // The statement holding the call, possibly as the first statement of `unsafe` blocks.
        let mut cur = node;
        for _ in 0..8 {
            let Some(p) = ctx.parent(cur) else { return };
            if p.kind() == "block"
                && let Some(first) = previous_statement(cur)
                && (cur.kind() == "expression_statement" || tail(p) == Some(cur))
                && let Some((call, recv)) = set_len(ctx, stmt_expr(cur))
                && call == node
            {
                check_pair(ctx, p, first, cur, call, recv);
                return;
            }
            cur = p;
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn uninit_vec() {
        check(
            "S7459",
            r#"
use std::mem::MaybeUninit;

struct V { buf: Vec<u8> }

impl V {
    fn grow(&mut self, n: usize) {
        self.buf.reserve(n); // Noncompliant
        unsafe { self.buf.set_len(n); }
    }
}

fn f(n: usize, mut w: Vec<u16>) -> Vec<u8> {
    let mut a: Vec<u8> = Vec::with_capacity(n); // Noncompliant {{Initialize this vector before using it.}}
    unsafe { a.set_len(n); }
    let mut b = Vec::<u32>::new(); // Noncompliant
    unsafe { b.set_len(n) };
    w.reserve(n); // Noncompliant
    unsafe { w.set_len(n); }
    let mut f: Vec<u8> = Vec::default(); // Noncompliant
    unsafe {
        f.set_len(n);
        f.set_len(n);
    }
    let mut h: Vec<u8>;
    h = Vec::with_capacity(n); // Noncompliant
    unsafe { h.set_len(n) }
    let mut i: Vec<u8> = vec![]; // Noncompliant
    unsafe { i.set_len(n) }
    let mut k = Vec::with_capacity(n); // Noncompliant
    unsafe { k.set_len(n) }
    k.push(1u64);
    let mut l: Vec<u8> = Vec::with_capacity(n); // Noncompliant
    unsafe { l.set_len(n); l.push(1); }
    let mut g: Vec<u8> = Default::default(); // Noncompliant
    unsafe { g.set_len(n) }
    let mut m: Vec<u8> = Vec::with_capacity(n); // Noncompliant
    unsafe {
        m.set_len(n)
    }
    unsafe {
        let mut v = Vec::with_capacity(n); // Noncompliant
        v.set_len(n);
        v
    }
}

fn ok<T>(n: usize, other: &mut Other) {
    let mut c: Vec<MaybeUninit<u8>> = Vec::with_capacity(n);
    unsafe { c.set_len(n); }
    let mut d = Vec::<u8>::with_capacity(n);
    let _x = 1;
    unsafe { d.set_len(n); }
    let mut e: Vec<u8> = Vec::with_capacity(n);
    unsafe { e.set_len(0); }
    let mut g: Vec<u8> = Vec::with_capacity(n);
    unsafe { let _y = 1; g.set_len(n) }
    let mut j: Vec<()> = Vec::with_capacity(n);
    unsafe { j.set_len(n) }
    let mut k = Vec::<[MaybeUninit<u8>; 4]>::with_capacity(n);
    unsafe { k.set_len(n) }
    let mut l: Vec<u8> = Vec::with_capacity(n);
    l.extend_from_slice(&[1]);
    unsafe { l.set_len(n) }
    // Element type unknown: declared elsewhere.
    let mut r: Vec<_> = make();
    r.reserve(n);
    unsafe { r.set_len(n) }
    let mut u = Vec::with_capacity(n);
    unsafe { u.set_len(n) }
    let _: Vec<MaybeUninit<u8>> = u;
    // Allowed on the statement.
    let mut s: Vec<u8> = Vec::with_capacity(n);
    #[allow(clippy::uninit_vec)]
    unsafe {
        s.set_len(n);
    }
    let mut t: Vec<u8> = Vec::with_capacity(n); // Noncompliant
    unsafe {
        #[allow(clippy::uninit_vec)]
        t.set_len(n);
    }
    // Not known to be a `Vec`.
    other.reserve(n);
    unsafe { other.set_len(n) }
    let mut o = make();
    unsafe { o.set_len(n) }
    let mut p = Vec::with_capacity(n);
    unsafe { q.set_len(n) }
}
"#,
        );
    }
}
