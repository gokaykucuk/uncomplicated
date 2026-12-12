//! Serde `visit_str` should be implemented when `visit_string` is (Clippy `serde_api_misuse`).
use crate::helpers_items::{glob_imports, impl_trait_path, signature_span};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["impl_item"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let Some(path) = impl_trait_path(ctx, node) else { return };
        let visitor = matches!(path.as_str(), "serde::de::Visitor" | "serde_core::de::Visitor")
            || (path == "Visitor" && (glob_imports(ctx, "serde::de") || glob_imports(ctx, "serde_core::de")));
        if !visitor {
            return;
        }
        let Some(body) = node.child_by_field_name("body") else { return };
        let mut visit_string = None;
        for item in named(body) {
            match item.kind() {
                "function_item" => match item.child_by_field_name("name").map(|n| ctx.text(n)) {
                    Some("visit_str") => return,
                    Some("visit_string") => visit_string = Some(item),
                    _ => {}
                },
                // A macro may define `visit_str`.
                "macro_invocation" => return,
                _ => {}
            }
        }
        if let Some(f) = visit_string {
            ctx.report_span(signature_span(f), message("S7460"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn serde_api_misuse() {
        check(
            "S7460",
            r#"
use serde::de::{self, Visitor};
struct V;
impl<'de> Visitor<'de> for V {
    type Value = String;
    fn visit_string<E: de::Error>(self, v: String) -> Result<String, E> { // Noncompliant {{Implement the `write_str` function as well.}}
        Ok(v)
    }
}
struct W;
impl<'de> serde::de::Visitor<'de> for W {
    type Value = String;
    fn visit_str<E: de::Error>(self, v: &str) -> Result<String, E> { Ok(v.into()) }
    fn visit_string<E: de::Error>(self, v: String) -> Result<String, E> { Ok(v) }
}
struct X;
impl<'de> de::Visitor<'de> for X {
    type Value = String;
    #[inline]
    fn visit_string<E>(self, v: String) -> Result<String, E> // Noncompliant
    where
        E: de::Error,
    {
        Ok(v)
    }
}
trait Visitor2 { fn visit_string(&self); }
impl Visitor2 for X { fn visit_string(&self) {} }
struct Y;
impl<'de> Visitor<'de> for Y {
    type Value = String;
    my_visit_str!();
    fn visit_string<E: de::Error>(self, v: String) -> Result<String, E> { Ok(v) }
}
"#,
        );
    }

    #[test]
    fn other_visitors() {
        check(
            "S7460",
            r#"
use other::Visitor;
struct V;
impl Visitor for V {
    fn visit_string(self, v: String) {}
}
"#,
        );
    }
}
