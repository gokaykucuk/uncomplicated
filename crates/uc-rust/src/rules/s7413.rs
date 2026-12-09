//! Await should be used for awaitable returns in async blocks and functions (Clippy
//! `async_yields_async`).
//!
//! An `async` block, or an `async` closure whose body is a block or a variable, whose value is
//! evidently a future: another `async` block, a call of an `async fn` (or of a function returning
//! `impl Future`) of this file, or a local bound to one of these. `async fn` bodies are not
//! checked (their return type is explicit), like in Clippy.
use crate::helpers_loops::{block_value, callee_sigs, reset_index};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["async_block", "closure_expression"]
    }

    fn run_once(&self, _: &Ctx<'_>) {
        reset_index();
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let value = if node.kind() == "async_block" {
            first_named(node).and_then(block_value)
        } else {
            let mut c = node.walk();
            if !node.children(&mut c).any(|ch| ch.kind() == "async") {
                return;
            }
            let Some(body) = node.child_by_field_name("body") else { return };
            match body.kind() {
                "block" => block_value(body),
                "identifier" => Some(body),
                _ => None,
            }
        };
        if let Some(v) = value
            && is_future(ctx, v, 0)
        {
            ctx.report(v, message("S7413"));
        }
    }
}

fn is_future(ctx: &Ctx<'_>, e: Nd<'_>, depth: u32) -> bool {
    if depth > 4 {
        return false;
    }
    let e = strip_parens(e);
    match e.kind() {
        "async_block" => true,
        "call_expression" => callee_sigs(ctx, e).is_some_and(|s| s.iter().all(|s| s.returns_future())),
        "identifier" => scope::binding_of(ctx, e)
            .filter(|b| b.kind == scope::BindingKind::Let && b.ty.is_none())
            .and_then(|b| b.init)
            .is_some_and(|i| is_future(ctx, i, depth + 1)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn async_yields_async() {
        check(
            "S7413",
            r#"
use std::future::Future;
async fn foo() -> i32 { 1 }
fn bar() -> i32 { 1 }
fn fut() -> impl Future<Output = i32> { async { 1 } }
struct S;
impl S {
    async fn m(&self) -> i32 { 1 }
    fn n(&self) {
        let a = async { self.m() }; // Noncompliant {{Add `.await` to the returned future within the async context.}}
        let b = async { self.m().await };
        let c = async { Self::m(self) }; // Noncompliant
    }
}

fn f() {
    let a = async { foo() }; // Noncompliant
    let b = async { foo().await };
    let c = async move { async { 1 } }; // Noncompliant
    let d = async { bar() };
    let e = async { fut() }; // Noncompliant
    let f = async {
        let x = 1;
        foo() // Noncompliant
    };
    let g = async {
        let x = foo();
        x // Noncompliant
    };
    let h = async || { foo() }; // Noncompliant
    let i = async || foo();
    let j = || async { foo() }; // Noncompliant
    let l = async {
        return foo();
    };
    let x = foo();
    let m = async move || x; // Noncompliant
    let n = async { (foo()) }; // Noncompliant
    let o = async { unknown() };
    let p = async { other::foo() };
}

async fn g() -> impl Future<Output = i32> {
    foo()
}

fn shadowed() {
    let foo = || 1;
    let a = async { foo() };
}
"#,
        );
    }
}
