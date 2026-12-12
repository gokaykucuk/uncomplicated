//! Variables should not be self-assigned (`clippy::self_assignment`).
//!
//! `place = place` where both sides are the same side-effect-free expression (variables, fields,
//! indexing, dereferences). Destructuring assignments (`(a, b) = (a, b)`) are desugared into
//! fresh bindings by the compiler, so Clippy doesn't see them as self-assignments.
use crate::helpers_ops::{same_value, with_parens};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["assignment_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let (Some(l), Some(r)) = (node.child_by_field_name("left"), node.child_by_field_name("right")) else { return };
        let place = strip_parens(l);
        let is_place = match place.kind() {
            "identifier" | "field_expression" | "index_expression" | "scoped_identifier" | "self" => true,
            "unary_expression" => unary(place).is_some_and(|(op, _)| op == "*"),
            _ => false,
        };
        if is_place && same_value(ctx, l, r) {
            ctx.report(with_parens(ctx, node), message("S1656"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn self_assignment() {
        check(
            "S1656",
            r#"
fn f(s: &mut S, p: &mut i32, a: i32) {
    s.x = s.x; // Noncompliant {{Remove or correct this useless self-assignment.}}
    *p = *p; // Noncompliant
    s.v[0] = s.v[0]; // Noncompliant
    let mut c = a;
    c = c; // Noncompliant
    c = (c); // Noncompliant
    s.a.b = s.a.b; // Noncompliant
    s.v[c] = // Noncompliant
        s.v[c];
}

fn compliant(s: &mut S, t: &S, a: i32, mut b: i32, mut c: i32) {
    s.x = t.x;
    c += c;
    s.v = s.v.clone();
    s.v[next()] = s.v[next()];
    (b, c) = (b, c);
    [b, c] = [b, c];
    b = c;
    s.x = s.y;
}

#[test]
fn in_tests_too() {
    let mut b = 2;
    b = b; // Noncompliant
}
"#,
        );
    }
}
