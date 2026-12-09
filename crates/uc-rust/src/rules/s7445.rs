//! `option_env!(..).unwrap()` should be `env!(..)` (`clippy::option_env_unwrap`).
//!
//! `unwrap()` or `expect(..)` called directly on `option_env!(..)` (Clippy doesn't recognize a
//! path-qualified `std::option_env!` or a parenthesized one).
use crate::helpers_api::method_name;
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["call_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        if !matches!(method_name(ctx, node), Some("unwrap" | "expect")) {
            return;
        }
        let Some(m) = method_call(ctx, node) else { return };
        if m.receiver.kind() != "macro_invocation" {
            return;
        }
        if m.receiver
            .child_by_field_name("macro")
            .is_some_and(|p| p.kind() == "identifier" && ctx.text(p) == "option_env")
        {
            ctx.report(node, message("S7445"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn option_env_unwrap() {
        check(
            "S7445",
            r#"
fn f() {
    let _ = option_env!("HOME").unwrap(); // Noncompliant {{Use `env!(...)` to ensure compile-time checking of the environment variable.}}
    let _ = option_env!("HOME").expect("x"); // Noncompliant
    let _ = option_env!("HOME")
        .unwrap(); // Noncompliant@-1
    let _ = env!("HOME");
    let _ = option_env!("HOME").unwrap_or("x");
    let _ = option_env!("HOME").map(|s| s.len());
    let _ = (option_env!("HOME")).unwrap(); // Clippy only looks at the macro itself
    let _ = std::option_env!("HOME").unwrap();
    let _ = std::env::var("HOME").unwrap();
}
"#,
        );
    }
}
