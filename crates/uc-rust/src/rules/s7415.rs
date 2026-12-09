//! Immutable variables should not be used in while loop conditions (Clippy
//! `while_immutable_condition`).
//!
//! A `while` condition (not `while let`) without calls or macros whose variables are all local
//! bindings that neither the body nor the condition can mutate. Any use we can't prove
//! read-only counts as a mutation: assignments, `&mut` borrows, method calls (the method may
//! take `&mut self`), uses in macros other than formatting, and by-value uses of a variable that
//! may be a `&mut` reference (they reborrow it). In a closure or async block, Clippy gives up
//! when the loop may mutate a captured variable; so do we.
use crate::helpers_loops::{
    Access, access_of, local_macro_mentions, macro_read_only, may_refer_to, occurrences, self_method_is_shared,
};
use crate::prelude::*;
use crate::scope::{Binding, BindingKind};

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["while_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let (Some(cond), Some(body)) = (node.child_by_field_name("condition"), node.child_by_field_name("body")) else {
            return;
        };
        if matches!(cond.kind(), "let_condition" | "let_chain") {
            return;
        }
        let Some(vars) = condition_vars(ctx, cond) else { return };
        if vars.is_empty() {
            return;
        }
        for v in &vars {
            for scope in [cond, body] {
                for occ in occurrences(ctx, scope, v.name) {
                    if may_refer_to(ctx, occ, v.decl) && may_mutate(ctx, occ, v) {
                        return;
                    }
                }
                // A macro defined in the function may assign the variable itself.
                if std::iter::once(scope)
                    .chain(ctx.descendants(scope))
                    .any(|d| d.kind() == "macro_invocation" && local_macro_mentions(ctx, d, v.name))
                {
                    return;
                }
            }
        }
        // In a closure or async block, a mutation of any captured variable makes Clippy give up.
        if let Some(boundary) =
            ctx.ancestors(node).find(|a| matches!(a.kind(), "closure_expression" | "async_block" | "function_item"))
            && boundary.kind() != "function_item"
            && mutates_captured(ctx, boundary, cond, body)
        {
            return;
        }
        ctx.report(cond, message("S7415"));
    }
}

/// A local variable used in the condition.
struct Var<'t> {
    name: &'t str,
    /// The binding's declaration (`None` for `self`).
    decl: Option<Nd<'t>>,
    /// The variable may be a `&mut` reference (by-value uses then reborrow it).
    may_be_mut_ref: bool,
    /// An immutable binding of a shared reference (`&self`, `x: &T`): method calls and moves
    /// can't mutate what it points to.
    shared_ref: bool,
}

/// Local variables of the condition; `None` when the condition calls something, uses a macro,
/// an `unsafe` block or a name we can't resolve (Clippy stops at calls).
fn condition_vars<'t>(ctx: &Ctx<'t>, cond: Nd<'t>) -> Option<Vec<Var<'t>>> {
    let mut vars: Vec<Var<'t>> = Vec::new();
    for d in std::iter::once(cond).chain(ctx.descendants(cond)) {
        match d.kind() {
            "call_expression" | "macro_invocation" | "closure_expression" | "await_expression" | "try_expression"
            | "unsafe_block" | "async_block" | "let_condition" | "let_chain" => return None,
            "self" => {
                if !vars.iter().any(|v| v.name == "self") {
                    let (may_be_mut_ref, shared_ref) = self_kind(ctx, cond);
                    vars.push(Var { name: "self", decl: None, may_be_mut_ref, shared_ref });
                }
            }
            "identifier" => {
                let parent = ctx.parent(d)?;
                if matches!(parent.kind(), "scoped_identifier" | "scoped_type_identifier" | "generic_type") {
                    continue;
                }
                let name = ctx.text(d);
                match scope::binding_of(ctx, d) {
                    Some(b) => {
                        if !vars.iter().any(|v| v.name == name && v.decl.is_some_and(|x| x.id() == b.decl.id())) {
                            let shared_ref = !b.mutable
                                && b.ty.is_some_and(|t| t.kind() == "reference_type" && !has_mut_specifier(t));
                            vars.push(Var {
                                name,
                                decl: Some(b.decl),
                                may_be_mut_ref: binding_may_be_mut_ref(ctx, &b),
                                shared_ref,
                            });
                        }
                    }
                    // A constant or a static: a `static mut` needs `unsafe`.
                    None if name.starts_with(|c: char| c.is_ascii_uppercase()) && !in_unsafe(ctx, cond) => {}
                    None => return None,
                }
            }
            _ => {}
        }
    }
    Some(vars)
}

/// Whether an occurrence of `v` may mutate it.
fn may_mutate(ctx: &Ctx<'_>, occ: Nd<'_>, v: &Var<'_>) -> bool {
    match access_of(ctx, occ).0 {
        Access::Read => false,
        Access::Method(_) | Access::Move | Access::Scrutinee(_) if v.shared_ref => false,
        Access::Method(name) if occ.kind() == "self" && access_of(ctx, occ).1.is_empty() => {
            !self_method_is_shared(ctx, occ, name)
        }
        Access::Mutate | Access::Method(_) => true,
        Access::Move => v.may_be_mut_ref,
        Access::Scrutinee(ref_mut) => ref_mut || v.may_be_mut_ref,
        Access::Macro => !macro_read_only(ctx, occ),
    }
}

/// Whether a binding may be a `&mut` reference, or a raw pointer (Clippy doesn't see writes
/// through a copied raw pointer; we stay silent there).
fn binding_may_be_mut_ref(ctx: &Ctx<'_>, b: &Binding<'_>) -> bool {
    if let Some(t) = b.ty {
        return (t.kind() == "reference_type" && has_mut_specifier(t)) || t.kind() == "pointer_type";
    }
    if b.kind != BindingKind::Let {
        return true;
    }
    let Some(init) = b.init.map(strip_parens) else { return true };
    if init.kind() == "type_cast_expression" {
        return init.child_by_field_name("type").is_none_or(|t| t.kind() == "pointer_type");
    }
    if is_literal(init) || matches!(init.kind(), "unary_expression" | "binary_expression") {
        return false;
    }
    match scope::infer_type(ctx, init) {
        Some(t) => t.starts_with("&mut"),
        None => true,
    }
}

fn has_mut_specifier(t: Nd<'_>) -> bool {
    let mut c = t.walk();
    t.children(&mut c).any(|ch| ch.kind() == "mutable_specifier")
}

/// (may be a `&mut` reference, is a shared reference) for `self`.
fn self_kind(ctx: &Ctx<'_>, at: Nd<'_>) -> (bool, bool) {
    let Some(f) = ctx.enclosing_fn_item(at) else { return (true, false) };
    let Some(p) = self_param(f) else { return (true, false) };
    if p.kind() != "self_parameter" {
        return (true, false);
    }
    let t: String = ctx.text(p).split_whitespace().collect();
    let by_ref = t.starts_with('&');
    let is_mut = t.contains("mut");
    match (by_ref, is_mut) {
        (true, false) => (false, true),
        (true, true) => (true, false),
        (false, _) => (false, false),
    }
}

/// Whether the loop may mutate a variable declared outside `boundary` (a closure or async block).
fn mutates_captured(ctx: &Ctx<'_>, boundary: Nd<'_>, cond: Nd<'_>, body: Nd<'_>) -> bool {
    let inside = |n: Nd<'_>| boundary.start_byte() <= n.start_byte() && n.end_byte() <= boundary.end_byte();
    for scope in [cond, body] {
        for d in std::iter::once(scope).chain(ctx.descendants(scope)) {
            if !matches!(d.kind(), "identifier" | "self") || crate::helpers_loops::is_binding_site(ctx, d) {
                continue;
            }
            if d.kind() == "identifier"
                && ctx.parent(d).is_some_and(|p| matches!(p.kind(), "scoped_identifier" | "scoped_type_identifier"))
            {
                continue;
            }
            let access = access_of(ctx, d).0;
            let read_only = match access {
                Access::Read => true,
                Access::Macro => macro_read_only(ctx, d),
                _ => false,
            };
            if read_only {
                continue;
            }
            let captured = d.kind() == "self" || scope::binding_of(ctx, d).is_none_or(|b| !inside(b.decl));
            if captured {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn immutable_conditions() {
        check(
            "S7415",
            r#"
struct P { x: i32, y: f64 }
impl P {
    fn look(&self) -> i32 { self.x }
    fn read_only(&self) {
        while self.x < 10 { // Noncompliant {{Ensure that variables within the while condition are mutated in the body of the loop.}}
            self.look();
        }
    }
    fn bumps(&mut self) {
        while self.x < 10 {
            self.bump();
        }
        while self.x < 10 {
            self.x += 1;
        }
        while self.x < 10 { // Noncompliant
            self.look();
        }
    }
}

fn locals(n: i32, flag: bool) {
    let i = 0;
    while i < 10 { // Noncompliant
        println!("x");
    }
    let i = 0;
    while i < n { // Noncompliant
        if cond() { break; }
    }
    let i = 0;
    while i < n { // Noncompliant
        take(i);
    }
    let i = 0;
    while i < 10 { // Noncompliant
        let i = 5;
    }
    while flag && true { // Noncompliant
    }
    let x = 3;
    while x > 0 { // Noncompliant
        println!("{}", x);
    }
    let i = 0;
    while (i < n) { // Noncompliant
        work();
    }
}

fn captured_by_move_closure() {
    let i = 0;
    let j = 5;
    let f = move || {
        let mut k = 0;
        while i < j { // Noncompliant
            k += 1;
        }
    };
}
"#,
        );
    }

    #[test]
    fn mutated_or_unknown() {
        check(
            "S7415",
            r#"
static mut SM: i32 = 0;
const C: i32 = 0;

fn f(n: i32, v: &Vec<i32>, r: &mut i32) {
    let mut i = 0;
    while i < n { i += 1; }
    while false {}
    while C > 1 {}
    let x = 1;
    while x < unsafe { SM } {}
    let i = 0;
    while i < v.len() {}
    while *r > 0 { dec(r); }
    let mut done = false;
    while !done {
        let p = &mut done;
        *p = true;
    }
    let mut a = [0; 4];
    while a[0] < 3 { a[1] += 1; }
    let mut p = P { x: 0, y: 0.0 };
    while p.x < 3 { p.y += 1.0; }
    let mut i = 0;
    while { i += 1; i < 10 } {}
    let (mut i, mut j) = (0, 0);
    while i < n { (i, j) = (i + 1, j); }
}

unsafe fn raw(e: *mut Emitter, indent: i32) {
    while (*e).column < indent {
        put(e);
    }
    let mut i = 0;
    while i < 3 { i.clone_from(&5); }
    let mut v = vec![1];
    while v[0] < 3 { v.push(1); }
    let o = Some(1);
    while let Some(y) = o { if cond() { break; } }
    while unknown < 3 {}
    let mut k = 0;
    while k < 3 { bump!(k); }
    macro_rules! step { () => { k += 1; }; }
    let mut k = 0;
    while k < 3 { step!(); }
    let mut k = 0;
    while k < 3 { match k { ref mut m => *m += 1 } }
    let mut i = 0;
    let f = || {
        while i < 10 { i += 1; }
    };
    let mut t = 0;
    let g = || {
        let j = 0;
        while j < 3 { t += 1; }
    };
}
"#,
        );
    }
}
