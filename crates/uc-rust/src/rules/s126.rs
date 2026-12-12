//! "if ... else if" constructs should end with "else" clauses (Clippy `else_if_without_else`).
//!
//! Clippy reports every `else if` that has no `else` of its own, on that `if` expression.
use crate::helpers_flow::is_else_if;
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["if_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        if is_else_if(ctx, node) && node.child_by_field_name("alternative").is_none() {
            ctx.report(node, message("S126"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn else_if_without_else() {
        check(
            "S126",
            r#"
fn f(x: i32, o: Option<i32>) -> i32 {
    if x == 0 {
        a();
    } else if x == 1 { // Noncompliant {{Add an `else` block to this `if`-`else if` chain.}}
        b();
    }
    if x == 0 {
    } else if x == 1 {
    } else {
    }
    if x == 0 {
    } else if x == 1 {
    } else if x == 2 { // Noncompliant
    }
    if x == 0 {
    } else {
        if x == 1 {
        } else if x == 2 { // Noncompliant
        }
    }
    if let Some(y) = o {
    } else if let Some(z) = o { // Noncompliant
    }
    if x == 0 {} else
    if x == 1 {} // Noncompliant
    let v = if x == 0 { 1 } else if x == 1 { 2 } else { 3 };
    if x == 0 {
        a();
    }
    if x == 0 {
    } else {
    }
    0
}
"#,
        );
    }
}
