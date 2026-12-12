//! `#[inline]` should not be used on trait methods without implementation (Clippy
//! `inline_fn_without_body`).
use crate::helpers_items::{attributes_named, is_trait_item, item_allows};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["function_signature_item"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        if !is_trait_item(ctx, node) {
            return;
        }
        if let Some(attr) = attributes_named(ctx, node, "inline").first()
            && !item_allows(ctx, node, "S7449")
        {
            ctx.report(*attr, message("S7449"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn inline_fn_without_body() {
        check(
            "S7449",
            r#"
trait T {
    #[inline] // Noncompliant {{Remove the `#[inline]` attribute from this trait method; it has no effect.}}
    fn a(&self);
    #[inline(always)] // Noncompliant
    fn b(&self);
    #[doc = "x"]
    #[inline(never)] // Noncompliant
    fn c(&self);
    #[inline]
    fn d(&self) {}
    #[cfg_attr(feature = "x", inline)]
    fn e(&self);
    #[inline] #[inline] // Noncompliant
    fn f(&self);
    fn g(&self);
    #[inline]
    #[allow(clippy::inline_fn_without_body)]
    fn h(&self);
    /// Docs.
    #[inline] // Noncompliant
    // A comment.
    fn i(&self) -> u8;
}
struct S;
impl S {
    #[inline]
    fn j(&self) {}
}
unsafe extern "C" {
    #[inline]
    pub fn k();
}
"#,
        );
    }
}
