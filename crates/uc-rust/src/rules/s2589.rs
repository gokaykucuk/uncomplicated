//! Boolean expressions should not be gratuitous (Clippy `overly_complex_bool_expr`).
//!
//! An `&&`/`||` expression (or the negation of one) whose value doesn't depend on one of its
//! terminals: `a && b || a` is `a`, `a && !a` is `false`, `x == 1 && x != 1` is `false`.
//! Terminals are compared like Clippy's `eq_expr_value` (calls and macros are never equal); a
//! comparison is the negation of another (`x < 1` / `x >= 1`) only when the operands are
//! evidently `Ord` (integers, `bool`, `char`, strings; not floats). Like Clippy, expressions
//! with more than 7 operators are skipped, and every `&&`/`||` sub-expression is checked on its
//! own.
use crate::helpers_cmp::{eq_expr_value, is_float, prim_type};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["binary_expression", "unary_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let logical = |n: Nd<'_>| matches!(binary_op(n), Some("&&" | "||"));
        if node.kind() == "unary_expression" {
            // `!(a && !a)`: only a negated `&&`/`||` can lose a terminal.
            let mut core = node;
            while let Some(("!", inner)) = unary(core) {
                core = strip_parens(inner);
            }
            if !logical(core) {
                return;
            }
        } else if !logical(node) {
            return;
        }
        if !in_fn_body(ctx, node) {
            return;
        }
        let mut b = Builder { ctx, terms: Vec::new(), leaves: 0 };
        let Some(expr) = b.run(node) else { return };
        if ops(&expr) > 7 {
            return;
        }
        let n = b.terms.len();
        if (0..n).any(|t| !depends_on(&expr, n, t)) {
            ctx.report(node, message("S2589"));
        }
    }
}

/// Clippy checks function and closure bodies, not `const`/`static` initializers.
fn in_fn_body(ctx: &Ctx<'_>, n: Nd<'_>) -> bool {
    ctx.ancestors(n)
        .find(|a| matches!(a.kind(), "function_item" | "closure_expression" | "const_item" | "static_item"))
        .is_some_and(|a| matches!(a.kind(), "function_item" | "closure_expression"))
}

#[derive(Debug)]
enum Bool {
    True,
    False,
    Term(usize),
    Not(Box<Bool>),
    And(Vec<Bool>),
    Or(Vec<Bool>),
}

struct Builder<'c, 't> {
    ctx: &'c Ctx<'t>,
    terms: Vec<Nd<'t>>,
    leaves: usize,
}

impl<'t> Builder<'_, 't> {
    fn run(&mut self, e: Nd<'t>) -> Option<Bool> {
        let e = strip_parens(e);
        if let Some(("!", inner)) = unary(e) {
            return Some(Bool::Not(Box::new(self.run(inner)?)));
        }
        match binary_op(e) {
            Some(op @ "&&") => return Some(Bool::And(self.extract(op, e, Vec::new())?)),
            Some(op @ "||") => return Some(Bool::Or(self.extract(op, e, Vec::new())?)),
            _ => {}
        }
        // A tree with more than 8 leaves has more than 7 operators: Clippy gives up.
        self.leaves += 1;
        if self.leaves > 8 {
            return None;
        }
        if e.kind() == "boolean_literal" {
            return Some(if self.ctx.text(e) == "true" { Bool::True } else { Bool::False });
        }
        self.terminal(e)
    }

    /// Operands of a chain of the same operator, flattened.
    fn extract(&mut self, op: &str, e: Nd<'t>, mut v: Vec<Bool>) -> Option<Vec<Bool>> {
        let (l, r) = operands(e)?;
        for side in [l, r] {
            let side = strip_parens(side);
            if binary_op(side) == Some(op) {
                v = self.extract(op, side, v)?;
            } else {
                v.push(self.run(side)?);
            }
        }
        Some(v)
    }

    fn terminal(&mut self, e: Nd<'t>) -> Option<Bool> {
        if diverges(self.ctx, e) {
            return None;
        }
        for (i, t) in self.terms.iter().enumerate() {
            if eq_expr_value(self.ctx, e, *t) {
                return Some(Bool::Term(i));
            }
            if negated_comparison(self.ctx, e, *t) {
                return Some(Bool::Not(Box::new(Bool::Term(i))));
            }
        }
        self.terms.push(e);
        Some(Bool::Term(self.terms.len() - 1))
    }
}

/// Expressions of type `!` make Clippy give up.
fn diverges(ctx: &Ctx<'_>, e: Nd<'_>) -> bool {
    match e.kind() {
        "return_expression" | "break_expression" | "continue_expression" | "loop_expression" => true,
        "macro_invocation" => {
            matches!(macro_name(ctx, e), Some("panic" | "unreachable" | "todo" | "unimplemented"))
        }
        _ => false,
    }
}

/// `x < y` and `x >= y` (same operands, same order) when `x` is evidently `Ord`.
fn negated_comparison(ctx: &Ctx<'_>, e: Nd<'_>, t: Nd<'_>) -> bool {
    let negate = |op: &str| match op {
        "==" => Some("!="),
        "!=" => Some("=="),
        ">" => Some("<="),
        ">=" => Some("<"),
        "<" => Some(">="),
        "<=" => Some(">"),
        _ => None,
    };
    let (Some(eo), Some(to)) = (binary_op(e), binary_op(t)) else { return false };
    let (Some((el, er)), Some((tl, tr))) = (operands(e), operands(t)) else { return false };
    negate(eo) == Some(to) && eq_expr_value(ctx, el, tl) && eq_expr_value(ctx, er, tr) && is_ord(ctx, el, er)
}

/// Whether the compared values are evidently of an `Ord` type.
fn is_ord(ctx: &Ctx<'_>, l: Nd<'_>, r: Nd<'_>) -> bool {
    if let Some(t) = prim_type(ctx, l).or_else(|| prim_type(ctx, r)) {
        return !is_float(t);
    }
    let literal = |e: Nd<'_>| match strip_parens(e) {
        n if n.kind() == "unary_expression" => {
            unary(n).is_some_and(|(op, i)| op == "-" && strip_parens(i).kind() == "integer_literal")
        }
        n => matches!(n.kind(), "integer_literal" | "char_literal" | "boolean_literal"),
    };
    let text = |e: Nd<'_>| {
        let e = strip_parens(e);
        e.kind() == "identifier"
            && scope::infer_type(ctx, e).is_some_and(|t| matches!(t.as_str(), "&str" | "String" | "str"))
    };
    literal(l) || literal(r) || text(l) || text(r)
}

/// Clippy's operator count: `n - 1` per `&&`/`||` of `n` operands, one per literal and per
/// negated group.
fn ops(b: &Bool) -> usize {
    match b {
        Bool::True | Bool::False => 1,
        Bool::Term(_) => 0,
        Bool::Not(inner) => usize::from(matches!(**inner, Bool::And(_) | Bool::Or(_))) + ops(inner),
        Bool::And(v) | Bool::Or(v) => v.len() - 1 + v.iter().map(ops).sum::<usize>(),
    }
}

fn eval(b: &Bool, bits: u32) -> bool {
    match b {
        Bool::True => true,
        Bool::False => false,
        Bool::Term(i) => bits >> i & 1 == 1,
        Bool::Not(inner) => !eval(inner, bits),
        Bool::And(v) => v.iter().all(|x| eval(x, bits)),
        Bool::Or(v) => v.iter().any(|x| eval(x, bits)),
    }
}

/// Whether flipping terminal `t` ever changes the value (`n` terminals, at most 8).
fn depends_on(b: &Bool, n: usize, t: usize) -> bool {
    (0u32..1 << n).filter(|bits| bits >> t & 1 == 0).any(|bits| eval(b, bits) != eval(b, bits | 1 << t))
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn gratuitous() {
        check(
            "S2589",
            r#"
struct S { a: bool, b: bool }

fn bools(a: bool, b: bool, c: bool, x: i32, f: f64, s: &S, o: Option<i32>, v: &[i32], t: &str, ch: char, u: u8) {
    let _ = a && b || a; // Noncompliant {{Simplify this boolean expression and eliminate unnecessary terminals.}}
    let _ = a && !a; // Noncompliant
    let _ = a || !a; // Noncompliant
    let _ = (a && !a) || b; // Noncompliant 2
    let _ = a || true; // Noncompliant
    let _ = a && false; // Noncompliant
    let _ = false && a; // Noncompliant
    let _ = x == 1 && x != 1; // Noncompliant
    let _ = x < 1 || x >= 1; // Noncompliant
    let _ = s.a && !s.a; // Noncompliant
    let _ = !(a && !a); // Noncompliant 2
    let _ = a && b && !a; // Noncompliant
    let _ = a && (a || b); // Noncompliant
    let _ = a || (a && b); // Noncompliant
    let _ = a && b || a && b || a && b || a && b || a && !a; // Noncompliant
    let _ = v[0] == 1 && v[0] != 1; // Noncompliant
    let _ = a && b || !a && b; // Noncompliant
    let _ = (a == b) || !(a == b); // Noncompliant
    let _ = a == b || a != b; // Noncompliant
    let _ = a && b || a && !b; // Noncompliant
    let _ = (x < 1) && !(x < 1); // Noncompliant
    let _ = a && (b || !b); // Noncompliant 2
    let _ = ch == 'a' && ch != 'a'; // Noncompliant
    let _ = t == "a" && t != "a"; // Noncompliant
    let _ = u as i32 == 1 && u as i32 != 1; // Noncompliant
    let _ = x == 1 && !(x == 1); // Noncompliant
    let _ = 1 < x && 1 >= x; // Noncompliant

    let _ = f < 1.0 || f >= 1.0;
    let _ = g() && !g();
    let _ = a || b;
    let _ = (a || b) && (a || c);
    let _ = x < 1 && 1 > x;
    let _ = a && b && c && a && b && c && a && b && c;
    let _ = o.is_some() && !o.is_some();
    let _ = !!a;
    let _ = true && false;
    let _ = x > 1 || x < 1 || x == 1;
    let _ = cfg!(unix) || cfg!(unix);
    let _ = a || cfg!(unix) && !cfg!(unix);
    if let Some(y) = o && a && !a {}
    let _ = x == 1 || 1 == x;
    let _ = x == 1 && 1 != x;
    let _ = a | b || a;
    let _ = y == z && y != z;
    let _ = a && !a || panic!(); // Noncompliant
    let _ = a && !a || return; // Noncompliant
}

fn closures(a: bool) -> bool {
    let k = |z: bool| z && !z; // Noncompliant
    a && !a // Noncompliant
}

const K: bool = true && !true;
static L: bool = A && !A;
"#,
        );
    }
}
