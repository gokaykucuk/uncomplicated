//! Related "if/else if" statements should not have the same condition (Clippy `ifs_same_cond`).
//!
//! Clippy groups the equal conditions of an `if` / `else if` chain and reports each group once,
//! on its first condition. Conditions with calls, macros or assignments never compare equal (they
//! may have side effects), except a method call on an immutable local initialized by its `let`
//! whose type has no interior mutability: `let v = ..; if v.is_empty() {} else if v.is_empty() {}`.
use crate::helpers_flow::{eq_expr, has_effectful_node, if_chain, is_else_if};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

/// Methods of interior-mutability types (`Cell::get`, `RefCell::borrow`, `Mutex::lock`...).
fn is_interior_mut_method(name: &str) -> bool {
    matches!(
        name,
        "get"
            | "set"
            | "take"
            | "replace"
            | "swap"
            | "load"
            | "store"
            | "borrow"
            | "borrow_mut"
            | "try_borrow"
            | "try_borrow_mut"
            | "lock"
            | "try_lock"
            | "read"
            | "write"
            | "try_read"
            | "try_write"
    ) || name.starts_with("fetch_")
        || name.starts_with("compare_")
}

const INTERIOR_MUT: &[&str] =
    &["Cell", "Mutex", "RwLock", "Atomic", "OnceLock", "LazyLock", "LazyCell", "*mut", "as_mut_ptr", "Bytes"];

/// Clippy's `method_caller_is_mutable`, inverted: the receiver is an immutable local initialized
/// by its `let`, of a type without interior mutability.
fn immutable_receiver(ctx: &Ctx<'_>, m: &MethodCall<'_>) -> bool {
    let recv = strip_parens(m.receiver);
    let Some(b) = scope::binding_of(ctx, recv) else { return false };
    let Some(init) = b.init else { return false };
    if b.kind != scope::BindingKind::Let || b.mutable {
        return false;
    }
    let mentions = |n: Nd<'_>| {
        let t = ctx.text(n);
        INTERIOR_MUT.iter().any(|w| t.contains(w))
    };
    if mentions(init) || b.ty.is_some_and(mentions) {
        return false;
    }
    // Without a type, a `Cell::get`-like method may still be on an interior-mutable value.
    b.ty.is_some() || scope::infer_type(ctx, recv).is_some() || !is_interior_mut_method(m.name)
}

/// Clippy's comparison of two conditions.
fn same_cond(ctx: &Ctx<'_>, a: Nd<'_>, b: Nd<'_>) -> bool {
    if let Some(m) = method_call(ctx, strip_parens(a)) {
        // Side effects are allowed when the receiver can't change.
        return immutable_receiver(ctx, &m) && eq_expr(ctx, a, b);
    }
    !has_effectful_node(ctx, a) && !has_effectful_node(ctx, b) && eq_expr(ctx, a, b)
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["if_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        if is_else_if(ctx, node) {
            return;
        }
        let conds = if_chain(node).conds;
        if conds.len() < 2 {
            return;
        }
        // Clippy's `search_same`: each condition joins the first group whose first condition it
        // equals.
        let mut groups: Vec<Vec<Nd<'_>>> = Vec::new();
        for c in conds {
            match groups.iter_mut().find(|g| same_cond(ctx, g[0], c)) {
                Some(g) => g.push(c),
                None => groups.push(vec![c]),
            }
        }
        groups.retain(|g| g.len() > 1);
        for g in groups {
            ctx.report_with(g[0], message("S1862"), g[1..].iter().map(|d| (span(*d), None)));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn same_conditions() {
        check(
            "S1862",
            r#"
const C: i32 = 1;
struct S { a: i32, v: Vec<i32> }
impl S {
    fn m(&self) {
        if self.a == 1 { // Noncompliant {{Eliminate or alter consecutive `if` statements that share the same condition to prevent potential copy-paste errors.}}
        } else if self.a == 1 {
        }
        if self.v.is_empty() {
        } else if self.v.is_empty() {
        }
    }
}
fn f(a: i32, b: i32, v: Vec<i32>, o: Option<i32>, t: (i32, i32)) {
    if a == b { // Noncompliant
    } else if a == b {
    }
    if a == b { // Noncompliant
    } else if b == a {
    }
    if a < b { // Noncompliant
    } else if b > a {
    }
    if a == 1 { // Noncompliant
    } else if a == 2 {
    } else if a == 1 {
    } else if (a == 1) {
    }
    if let Some(x) = o { // Noncompliant
    } else if let Some(x) = o {
    }
    if a + 1 == b { // Noncompliant
    } else if a+1 == b {
    }
    if a == C && b == 2 { // Noncompliant
    } else if b == 2 && a == C {
    }
    if !(v[0] == 1) { // Noncompliant
    } else if !(v[0] == 1) {
    }
    if t.0 == 0x1 { // Noncompliant
    } else if t.0 == 1 {
    }
    let w = vec![1];
    if w.is_empty() { // Noncompliant
    } else if w.is_empty() {
    }
    let x = if a > 2 { 1 } else if a > 2 { 2 } else { 3 }; // Noncompliant

    // Side effects: calls, macros, method calls on parameters or mutable locals.
    if g() {
    } else if g() {
    }
    if v.is_empty() {
    } else if v.is_empty() {
    }
    if w.len() == 0 {
    } else if w.len() == 0 {
    }
    let mut z = vec![1];
    if z.is_empty() {
    } else if z.is_empty() {
    }
    let c = Cell::new(true);
    if c.get() {
    } else if c.get() {
    }
    if matches!(o, Some(_)) {
    } else if matches!(o, Some(_)) {
    }
    // Different conditions, or not an `else if` chain.
    if a == 1 {
    } else if a == 2 {
    }
    if a == 1 {
    } else {
        if a == 1 {}
    }
    if a == 1 {}
    if a == 1 {}
    if a - b == 0 {
    } else if b - a == 0 {
    }
    if a == b { // Noncompliant
    } else if a == 1 {
    } else if b == a {
    }
}
"#,
        );
    }
}
