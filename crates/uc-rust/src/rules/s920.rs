//! Match expression conditions should not have boolean type (Clippy `match_bool`).
//!
//! Clippy reports a `match` on a `bool` with exactly two arms whose patterns bind nothing. The
//! scrutinee is known to be a `bool` when an arm pattern is `true` or `false`, or when the
//! expression is a comparison, a `&&`/`||`, a `bool` local or `matches!`.
use crate::helpers_flow::{alternatives, arm_pattern, arms_have_cfg, expr_type, match_arms, pattern_binds};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

fn is_bool_expr(ctx: &Ctx<'_>, e: Nd<'_>) -> bool {
    let e = strip_parens(e);
    match e.kind() {
        "macro_invocation" => macro_name(ctx, e) == Some("matches"),
        "unary_expression" => matches!(unary(e), Some(("!", inner)) if is_bool_expr(ctx, inner)),
        _ => expr_type(ctx, e).as_deref() == Some("bool"),
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["match_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let arms = match_arms(node);
        if arms.len() != 2 || arms_have_cfg(ctx, &arms) {
            return;
        }
        let patterns: Vec<Option<Nd<'_>>> = arms.iter().map(|a| arm_pattern(*a)).collect();
        if patterns.iter().flatten().any(|p| pattern_binds(ctx, *p)) {
            return;
        }
        let bool_pattern =
            patterns.iter().flatten().flat_map(|p| alternatives(*p)).any(|p| p.kind() == "boolean_literal");
        let Some(scrutinee) = node.child_by_field_name("value") else { return };
        if bool_pattern || is_bool_expr(ctx, scrutinee) {
            ctx.report(node, message("S920"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn match_bool() {
        check(
            "S920",
            r#"
const T: bool = true;
fn f(x: i32, b: bool, o: Option<bool>, y: u8) {
    match x > 1 { // Noncompliant {{Replace this `match` expression with an `if-else` expression.}}
        true => g(),
        false => g(),
    }
    match b { // Noncompliant
        true => g(),
        _ => g(),
    }
    match b { // Noncompliant
        true if x > 1 => g(),
        _ => {}
    }
    match b { // Noncompliant
        T => g(),
        _ => g(),
    }
    let v = match h() { // Noncompliant
        true => 1,
        false => 2,
    };
    match !b { // Noncompliant
        _ if x > 0 => g(),
        _ => g(),
    }
    match matches!(o, Some(_)) { // Noncompliant
        true => g(),
        _ => g(),
    }
    match b {
        // a comment
        false | true => g(), // Noncompliant@-2
        _ => g(),
    }

    // One arm, three arms, bindings, non-bool scrutinees.
    match b {
        true | false => g(),
    }
    match b {
        true => g(),
        false => g(),
        _ => g(),
    }
    match b {
        z => g(),
    }
    match b {
        true => g(),
        z => g(),
    }
    match b {
        z @ true => g(),
        _ => g(),
    }
    match o {
        Some(true) => g(),
        _ => g(),
    }
    match (b, b) {
        (true, _) => g(),
        _ => g(),
    }
    match y {
        0 => g(),
        _ => g(),
    }
    match h() {
        _ if x > 0 => g(),
        _ => g(),
    }
    match b {
        #[cfg(unix)]
        true => g(),
        _ => g(),
    }
}
"#,
        );
    }
}
