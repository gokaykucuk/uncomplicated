//! Non-empty statements should change control flow or have at least one side-effect (Clippy
//! `no_effect`).
//!
//! Clippy reports `expr;` statements built only from literals, closures, local variables, field
//! accesses, indexing, operators, casts, references, tuples, arrays, ranges and struct or variant
//! constructors, when no value with a significant `Drop` is involved and the top-level operator
//! isn't overloaded. A bare path (`x;`) is left to rustc. Without types, variables must have a
//! known type without drop glue, operands of the top-level operator a primitive type, and
//! constructed types must be `Some`/`Ok`/`Err` or declared in the file without a `Drop` impl.
use crate::helpers_flow::{expr_type, is_prim, no_drop_type, semi_statement};
use crate::prelude::*;
use std::cell::OnceCell;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

/// Clippy's `peel_blocks`: `{ { e } }` → `e`.
fn peel_blocks(mut e: Nd<'_>) -> Nd<'_> {
    loop {
        e = strip_parens(e);
        if e.kind() != "block" {
            return e;
        }
        match (block_tail(e), named(e).len()) {
            (Some(t), 1) => e = t,
            (Some(t), 2) if named(e)[0].kind() == "label" => e = t,
            _ => return e,
        }
    }
}

fn is_path(e: Nd<'_>) -> bool {
    matches!(e.kind(), "identifier" | "scoped_identifier" | "self" | "generic_function")
}

/// Types declared in this file (structs, enums, unions) and those with a `Drop` impl here.
struct LocalTypes<'t> {
    declared: FxHashSet<&'t str>,
    dropped: FxHashSet<&'t str>,
}

fn local_types<'t>(ctx: &Ctx<'t>) -> LocalTypes<'t> {
    let mut types = LocalTypes { declared: FxHashSet::default(), dropped: FxHashSet::default() };
    for n in &ctx.nodes {
        match n.kind() {
            "struct_item" | "enum_item" | "union_item" => {
                if let Some(name) = n.child_by_field_name("name") {
                    types.declared.insert(ctx.text(name));
                }
            }
            "impl_item" => {
                if n.child_by_field_name("trait").is_some_and(|t| type_name(ctx, t) == "Drop")
                    && let Some(t) = n.child_by_field_name("type")
                {
                    types.dropped.insert(type_name(ctx, t));
                }
            }
            _ => {}
        }
    }
    types
}

/// The rule's walk over a file; the file's types are collected on first need.
struct Check<'a, 't> {
    ctx: &'a Ctx<'t>,
    types: OnceCell<LocalTypes<'t>>,
}

impl<'t> Check<'_, 't> {
    /// A type declared in this file without a `Drop` impl here.
    fn local_type_without_drop(&self, name: &str) -> bool {
        let types = self.types.get_or_init(|| local_types(self.ctx));
        name != "Self" && types.declared.contains(name) && !types.dropped.contains(name)
    }

    /// Whether a constructed value of this path has no significant drop (given fields that have none).
    fn ctor_without_drop(&self, path: Nd<'t>) -> bool {
        let resolved = resolve(self.ctx, &path_text(self.ctx, path));
        if matches!(
            resolved.as_str(),
            "std::option::Option::Some" | "std::result::Result::Ok" | "std::result::Result::Err"
        ) {
            return true;
        }
        ctor_type(self.ctx, path).is_some_and(|t| self.local_type_without_drop(t))
    }

    /// Clippy's `has_no_effect`.
    fn has_no_effect(&self, e: Nd<'t>) -> bool {
        let ctx = self.ctx;
        let e = peel_blocks(e);
        match e.kind() {
            "integer_literal" | "float_literal" | "string_literal" | "raw_string_literal" | "char_literal"
            | "boolean_literal" | "closure_expression" | "unit_expression" => true,
            // Paths: a value with a significant drop would be dropped.
            "identifier" | "self" | "scoped_identifier" => expr_type(ctx, e).is_some_and(|t| no_drop_type(&t)),
            "binary_expression" | "index_expression" | "array_expression" | "tuple_expression" => {
                named(e).iter().all(|c| self.has_no_effect(*c))
            }
            "unary_expression" | "type_cast_expression" | "reference_expression" => e
                .child_by_field_name("value")
                .or_else(|| named(e).first().copied())
                .is_some_and(|v| self.has_no_effect(v)),
            "field_expression" => e.child_by_field_name("value").is_some_and(|v| self.has_no_effect(v)),
            "range_expression" => named(e).iter().all(|c| self.has_no_effect(*c)),
            "call_expression" => {
                let Some(f) = e.child_by_field_name("function") else { return false };
                let f = if f.kind() == "generic_function" { f.child_by_field_name("function").unwrap_or(f) } else { f };
                matches!(f.kind(), "identifier" | "scoped_identifier")
                    && self.ctor_without_drop(f)
                    && call_args(e).iter().all(|a| self.has_no_effect(*a))
            }
            "struct_expression" => {
                let Some(name) = e.child_by_field_name("name") else { return false };
                let ty = type_name(ctx, name);
                let fields_ok = e.child_by_field_name("body").is_some_and(|body| {
                    named(body).iter().all(|f| match f.kind() {
                        "field_initializer" => f.child_by_field_name("value").is_some_and(|v| self.has_no_effect(v)),
                        "shorthand_field_initializer" => named(*f).first().is_some_and(|v| self.has_no_effect(*v)),
                        "base_field_initializer" => named(*f).first().is_some_and(|v| self.has_no_effect(*v)),
                        _ => false,
                    })
                });
                fields_ok && self.local_type_without_drop(ty)
            }
            "array_expression_repeat" => named(e).iter().all(|c| self.has_no_effect(*c)),
            _ => false,
        }
    }
}

/// The type a constructor path builds: `Foo` for `Foo`, `Foo::A`, `Self`.
fn ctor_type<'t>(ctx: &Ctx<'t>, path: Nd<'t>) -> Option<&'t str> {
    let text = ctx.text(path);
    let segs: Vec<&str> = text.split("::").map(str::trim).collect();
    let last = *segs.last()?;
    if !last.starts_with(|c: char| c.is_ascii_uppercase()) {
        return None;
    }
    match segs.as_slice() {
        // `Foo(..)` is a tuple struct (or a variant imported with `use Enum::*`: unknown).
        [one] => Some(one),
        // `Enum::Variant(..)`
        [.., ty, _] if ty.starts_with(|c: char| c.is_ascii_uppercase()) => Some(ty),
        _ => None,
    }
}

/// Clippy's `is_operator_overridden`: a top-level operator on non-primitive operands calls a
/// trait method, which may have side effects.
fn operator_may_be_overloaded(ctx: &Ctx<'_>, e: Nd<'_>) -> bool {
    let prim = |n: Nd<'_>| expr_type(ctx, n).is_some_and(|t| is_prim(&t));
    match e.kind() {
        "binary_expression" => {
            if matches!(binary_op(e), Some("&&" | "||")) {
                return false;
            }
            !operands(e).is_some_and(|(l, r)| prim(l) && prim(r))
        }
        "unary_expression" => match unary(e) {
            Some(("*", inner)) => !expr_type(ctx, inner)
                .is_some_and(|t| t.starts_with('&') || t.starts_with("*const") || t.starts_with("*mut")),
            Some((_, inner)) => !prim(inner),
            None => true,
        },
        _ => false,
    }
}

impl RustRule for Rule {
    // One walk per file, so that the file's types are collected at most once.
    fn run_once(&self, ctx: &Ctx<'_>) {
        let check = Check { ctx, types: OnceCell::new() };
        for &node in &ctx.nodes {
            if node.kind() != "expression_statement" {
                continue;
            }
            // Statements outside a block (`include!`d snippets) aren't Rust code on their own.
            if ctx.parent(node).is_none_or(|p| p.kind() != "block") {
                continue;
            }
            let Some((expr, end)) = semi_statement(node) else { continue };
            // `x;` is rustc's `path_statements`.
            if is_path(strip_parens(expr)) {
                continue;
            }
            let e = peel_blocks(expr);
            if operator_may_be_overloaded(ctx, e) || !check.has_no_effect(e) {
                continue;
            }
            ctx.report_span(Span::new(node.start_byte() as u32, end as u32), message("S905"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn no_effect() {
        check(
            "S905",
            r#"
struct P { x: i32 }
struct D { x: i32 }
impl Drop for D { fn drop(&mut self) {} }
struct T(i32);
enum E { A(i32), B }
struct S { a: i32, v: Vec<i32> }
impl S {
    fn m(&self) {
        self.a; // Noncompliant {{Remove or correct this statement, as it has no effect.}}
        self.v[0]; // Noncompliant
        &self.a; // Noncompliant
        self.compute();
    }
    fn n(self) {
        self.a;
    }
}
fn f(a: i32, b: i32, s: String, v: Vec<i32>, r: &i32, arr: [i32; 3], o: Option<i32>, x: bool, y: bool, w: W) {
    0; // Noncompliant
    "x"; // Noncompliant
    1 + 2; // Noncompliant
    a + b; // Noncompliant
    a == b; // Noncompliant
    &a; // Noncompliant
    -a; // Noncompliant
    !a; // Noncompliant
    a as u8; // Noncompliant
    (a, b); // Noncompliant
    [a, b]; // Noncompliant
    [a; 3]; // Noncompliant
    P { x: 1 }; // Noncompliant
    T(1); // Noncompliant
    E::A(1); // Noncompliant
    Some(a); // Noncompliant
    Ok::<i32, i32>(1); // Noncompliant
    || 1; // Noncompliant
    |z: i32| z + 1; // Noncompliant
    0..10; // Noncompliant
    a..=b; // Noncompliant
    ..; // Noncompliant
    { 1 }; // Noncompliant
    { a + 1 }; // Noncompliant
    &s; // Noncompliant
    v[0]; // Noncompliant
    arr[0]; // Noncompliant
    a > 1 && b > 2; // Noncompliant
    x || y; // Noncompliant
    1.0 + 2.0; // Noncompliant
    'c'; // Noncompliant
    ((1)); // Noncompliant
    (1, 2).0; // Noncompliant
    &&a; // Noncompliant
    i32::MAX + 1; // Noncompliant
    1 << 2; // Noncompliant
    *r; // Noncompliant
    &o; // Noncompliant

    // Paths are rustc's; calls, macros and assignments have effects.
    a;
    (a);
    E::B;
    None::<i32>;
    s.len();
    g();
    println!("x");
    a.max(b);
    let c = a + 1;
    // Drop: a type with a `Drop` impl, values of unknown types.
    D { x: 1 };
    &w;
    Foo(1);
    // Overloadable operators on non-primitive or unknown operands.
    s == "x";
    o == None;
    q + 1;
    -q;
    *q;
    unsafe { 1 };
    if a > 1 { 1 } else { 2 };
    match a { _ => 1 };
}
fn g2() -> i32 {
    5; // Noncompliant
    0
}
"#,
        );
    }
}
