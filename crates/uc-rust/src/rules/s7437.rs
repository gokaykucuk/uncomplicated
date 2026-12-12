//! Variables should be swapped using `std::mem::swap` (Clippy `almost_swapped`).
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

/// The two sides of `lhs = rhs;` or `let lhs = rhs;`.
struct Assign<'t> {
    stmt: Nd<'t>,
    lhs: Nd<'t>,
    /// `let` binding: the left side is a new name.
    binding: bool,
    rhs: Nd<'t>,
}

fn parse<'t>(ctx: &Ctx<'t>, stmt: Nd<'t>) -> Option<Assign<'t>> {
    match stmt.kind() {
        "expression_statement" => {
            // A statement with `;` (a `b = a` tail expression is not a statement).
            if stmt.child(stmt.child_count().checked_sub(1)?)?.kind() != ";" {
                return None;
            }
            let e = statement_expr(stmt)?;
            (e.kind() == "assignment_expression").then_some(())?;
            Some(Assign {
                stmt,
                lhs: e.child_by_field_name("left")?,
                binding: false,
                rhs: e.child_by_field_name("right")?,
            })
        }
        "let_declaration" => {
            if stmt.child_by_field_name("alternative").is_some() {
                return None;
            }
            let mut pat = stmt.child_by_field_name("pattern")?;
            if pat.kind() == "ref_pattern" {
                pat = named(pat).into_iter().next()?;
            }
            (pat.kind() == "identifier" && !ctx.text(pat).starts_with(char::is_uppercase)).then_some(())?;
            Some(Assign { stmt, lhs: pat, binding: true, rhs: stmt.child_by_field_name("value")? })
        }
        _ => None,
    }
}

/// Places Clippy compares by value: paths, field and index accesses, derefs and literals (no
/// calls, which may have side effects).
fn is_place(n: Nd<'_>) -> bool {
    let ok = |k: &str| {
        matches!(
            k,
            "identifier"
                | "self"
                | "field_expression"
                | "field_identifier"
                | "index_expression"
                | "unary_expression"
                | "integer_literal"
                | "scoped_identifier"
                | "parenthesized_expression"
                | "string_literal"
                | "char_literal"
                | "boolean_literal"
        )
    };
    let mut c = n.walk();
    ok(n.kind()) && n.named_children(&mut c).all(|ch| is_place(ch))
}

/// Whether `rhs` is the left side of `a` (parentheses aside: Clippy compares HIR).
fn same(ctx: &Ctx<'_>, a: &Assign<'_>, rhs: Nd<'_>) -> bool {
    let rhs = strip_parens(rhs);
    if a.binding {
        rhs.kind() == "identifier" && ctx.text(rhs) == ctx.text(a.lhs)
    } else {
        let lhs = strip_parens(a.lhs);
        is_place(lhs) && is_place(rhs) && ctx.same_tokens(lhs, rhs)
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["block"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let items = block_items(node);
        for w in items.windows(2) {
            let (Some(first), Some(second)) = (parse(ctx, w[0]), parse(ctx, w[1])) else { continue };
            // `a = b; b = a;` (but not `a = b; a = a;`).
            if same(ctx, &first, second.rhs) && same(ctx, &second, first.rhs) && !same(ctx, &second, second.rhs) {
                ctx.report_span(
                    Span::new(first.stmt.start_byte() as u32, second.rhs.end_byte() as u32),
                    message("S7437"),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn almost_swapped() {
        check(
            "S7437",
            r#"
struct P { x: i32, y: i32, v: Vec<i32> }
fn f(mut a: i32, mut b: i32, p: &mut P, v: &mut [i32], q: &mut &mut i32, r: &mut &mut i32) {
    a = b; // Noncompliant {{Use `std::mem::swap(&mut var1, &mut var2)` instead of `var1 = var2; var2 = var1;`.}}
    b = a;
    p.x = p.y; // Noncompliant
    p.y = p.x;
    v[0] = v[1]; // Noncompliant
    v[1] = v[0];
    let t = a; // Noncompliant
    let mut a = t;
    a = b; a = a;
    let c = b; // Noncompliant
    b = c;
    a = b; // Noncompliant
    let mut b = a;
    {
        a = b;
        b = a
    }
    p.v[0] = p.v[1]; // Noncompliant
    p.v[1] = p.v[0];
    let mut q = (1, 2);
    q.0 = q.1; // Noncompliant
    q.1 = q.0;
    let mut w = vec![1];
    w[g()] = w[h()];
    w[h()] = w[g()];
    let mut s = String::new();
    let mut r = String::new();
    s = r.clone();
    r = s.clone();
    let t = a;
    a = b;
    b = t;
    let (x, y) = (a, b);
    let y = x;
    *p.v = vec![]; *p.v = vec![];
    (a) = b; // Noncompliant
    b = a;
    **q = **r; // Noncompliant
    **r = **q;
    a = -b;
    b = -a;
    let x: i32 = a; // Noncompliant
    a = x;
}
"#,
        );
    }
}
