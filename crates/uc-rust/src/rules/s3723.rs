//! Array elements should be separated by commas (Clippy `possible_missing_comma`).
use crate::helpers_items::char_col;
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["array_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        // `[x; n]` is a repeat expression.
        if node.child_by_field_name("length").is_some() {
            return;
        }
        for element in named(node) {
            // An element `a <newline> - b` whose operator (`-`, `*`, `&&`: those with a unary
            // twin) starts a line no further right than the left operand.
            let Some(op) = element.child_by_field_name("operator") else { continue };
            if element.kind() != "binary_expression" || !matches!(op.kind(), "-" | "*" | "&&") {
                continue;
            }
            let Some(lhs) = element.child_by_field_name("left") else { continue };
            if ctx.src[lhs.end_byte()..op.start_byte()].contains('\n')
                && char_col(ctx.src, op.start_byte()) <= char_col(ctx.src, lhs.start_byte())
            {
                let at = lhs.end_byte() as u32;
                ctx.report_span(Span::new(at, at), message("S3723"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn possible_missing_comma() {
        check(
            "S3723",
            r#"
fn f(a: i32, b: i32, t: bool, u: bool) {
    let x = [
        -1, -2, -3 // Noncompliant {{Ensure that array elements are separated by commas, especially when they contain binary operator expressions.}}
        -4, -5, -6,
    ];
    let y = [
        1, 2 // Noncompliant
          - 3,
    ];
    let z = [
        a // Noncompliant
        * b,
        a
        + b,
        a
        & b,
        a
        / b,
    ];
    let w = [
        t // Noncompliant
        && u,
        t
        || u,
    ];
    let v = vec![
        -1, -2
        -3,
    ];
    let q = [1 + 2 // Noncompliant
    - 3];
    let r = [
        a + b // Noncompliant
        - a,
        (a
        - b),
        a - b
        * a,
        a
            - b,
        a -
        b,
    ];
    let s = &[
        &x[0] // Noncompliant
        -1,
    ];
    let tt = [a // Noncompliant
        - b];
    let rep = [a
        - b; 3];
    let c = [
        a, /* x */ b // Noncompliant
        - a,
        foo(
            a,
        ) // Noncompliant
        - 1,
    ];
    let nested = [[1, 2 // Noncompliant
        -3]];
}
"#,
        );
    }
}
