//! Functions should not have too many parameters (Clippy `too_many_arguments`).
use crate::helpers_items::{fn_abi, is_trait_item, signature_span};
use crate::prelude::*;

pub struct Rule {
    max: usize,
}

impl Rule {
    pub fn new(p: &Params) -> Self {
        Self { max: p.u32("max", 7) as usize }
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["function_item", "function_signature_item"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        // Signatures: only required trait methods (not foreign functions).
        if node.kind() == "function_signature_item" && !is_trait_item(ctx, node) {
            return;
        }
        // Trait impls can't choose their parameters; other ABIs are FFI.
        if enclosing_impl(ctx, node).is_some_and(|(_, tr)| tr.is_some())
            || fn_abi(ctx, node).is_some_and(|a| a != "Rust")
        {
            return;
        }
        let Some(params) = node.child_by_field_name("parameters") else { return };
        let count = named(params).iter().filter(|p| matches!(p.kind(), "parameter" | "self_parameter")).count();
        if count > self.max {
            ctx.report_span(signature_span(node), message("S107"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn too_many_arguments() {
        check(
            "S107",
            r#"
pub fn seven(a: u8, b: u8, c: u8, d: u8, e: u8, f: u8, g: u8) {}
pub fn eight(a: u8, b: u8, c: u8, d: u8, e: u8, f: u8, g: u8, h: u8) {} // Noncompliant {{Refactor the function to reduce the number of parameters.}}
pub struct S;
impl S {
    pub fn m(&self, a: u8, b: u8, c: u8, d: u8, e: u8, f: u8, g: u8) {} // Noncompliant
    pub fn m2(self, a: u8, b: u8, c: u8, d: u8, e: u8, f: u8) {}
    fn m3(self: Box<Self>, a: u8, b: u8, c: u8, d: u8, e: u8, f: u8, g: u8) {} // Noncompliant
}
pub trait T {
    fn required(&self, a: u8, b: u8, c: u8, d: u8, e: u8, f: u8, g: u8); // Noncompliant
    fn provided(&self, a: u8, b: u8, c: u8, d: u8, e: u8, f: u8, g: u8) {} // Noncompliant
    unsafe extern "C" fn ffi(a: u8, b: u8, c: u8, d: u8, e: u8, f: u8, g: u8, h: u8);
}
impl T for S {
    fn required(&self, a: u8, b: u8, c: u8, d: u8, e: u8, f: u8, g: u8) {}
}
pub extern "C" fn c_abi(a: u8, b: u8, c: u8, d: u8, e: u8, f: u8, g: u8, h: u8) {}
pub extern fn c_abi2(a: u8, b: u8, c: u8, d: u8, e: u8, f: u8, g: u8, h: u8) {}
pub extern "Rust" fn rust_abi(a: u8, b: u8, c: u8, d: u8, e: u8, f: u8, g: u8, h: u8) {} // Noncompliant
unsafe extern "C" {
    pub fn foreign(a: u8, b: u8, c: u8, d: u8, e: u8, f: u8, g: u8, h: u8);
}
pub fn outer() {
    fn inner(a: u8, b: u8, c: u8, d: u8, e: u8, f: u8, g: u8, h: u8) {} // Noncompliant
    let closure = |a: u8, b: u8, c: u8, d: u8, e: u8, f: u8, g: u8, h: u8| {};
}
#[inline]
pub async fn multi_line( // Noncompliant
    a: u8, b: u8, c: u8, d: u8, e: u8, f: u8, g: u8, h: u8,
) -> u8 { 0 }
pub const unsafe fn patterns((a, b): (u8, u8), c: u8, d: u8, e: u8, f: u8, g: u8, h: u8, _: u8) {} // Noncompliant
pub type F = fn(u8, u8, u8, u8, u8, u8, u8, u8);
#[allow(clippy::too_many_arguments)]
pub fn allowed(a: u8, b: u8, c: u8, d: u8, e: u8, f: u8, g: u8, h: u8) {}
"#,
        );
    }

    #[test]
    fn max_parameter() {
        check_with(
            "S107",
            serde_json::json!({"max": 2}),
            r#"
fn two(a: u8, b: u8) {}
fn three(a: u8, b: u8, c: u8) {} // Noncompliant
"#,
        );
    }
}
