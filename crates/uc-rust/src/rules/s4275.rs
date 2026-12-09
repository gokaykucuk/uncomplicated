//! Getters should access the expected fields (Clippy `misnamed_getters`).
use crate::helpers_items::{ident_name, struct_fields};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["function_item"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let Some((imp, _)) = enclosing_impl(ctx, node) else { return };
        // Only `self`, `&self` or `&mut self`.
        let Some(params) = node.child_by_field_name("parameters") else { return };
        let params = named(params);
        let [this] = params.as_slice() else { return };
        if this.kind() != "self_parameter" {
            return;
        }
        let self_text = ctx.text(*this);
        let ref_mut = self_text.starts_with('&') && named(*this).iter().any(|c| c.kind() == "mutable_specifier");
        let Some(name) = node.child_by_field_name("name") else { return };
        let mut name = ident_name(ctx.text(name));
        if ref_mut {
            let Some(n) = name.strip_suffix("_mut") else { return };
            name = n;
        }
        if is_unsafe_fn(ctx, node) {
            name = name.strip_suffix("_unchecked").unwrap_or(name);
        }
        // Body: a single expression, possibly in an `unsafe` block: `&self.x`, `&mut self.x`,
        // `self.x`.
        let Some(mut expr) = node.child_by_field_name("body").and_then(single_expr) else { return };
        if expr.kind() == "unsafe_block"
            && let Some(inner) = named(expr).first().and_then(|b| single_expr(*b))
        {
            expr = inner;
        }
        if expr.kind() == "reference_expression"
            && let Some(v) = expr.child_by_field_name("value")
        {
            expr = v;
        }
        if expr.kind() != "field_expression" {
            return;
        }
        let (Some(data), Some(field)) = (expr.child_by_field_name("value"), expr.child_by_field_name("field")) else {
            return;
        };
        let used = ident_name(ctx.text(field));
        if field.kind() != "field_identifier" || used == name {
            return;
        }
        // The struct whose field is read: `Self`, or the type of a field of `Self` (sub-getters).
        let Some(self_ty) = imp.child_by_field_name("type") else { return };
        let Some(mut fields) = struct_fields(ctx, type_name(ctx, self_ty)) else { return };
        match data.kind() {
            "self" => {}
            "field_expression" => {
                let (Some(v), Some(f)) = (data.child_by_field_name("value"), data.child_by_field_name("field")) else {
                    return;
                };
                if v.kind() != "self" {
                    return;
                }
                let Some((_, ty)) = fields.iter().find(|(n, _)| n == ident_name(ctx.text(f))) else { return };
                let ty = ty.split('<').next().unwrap_or("").rsplit("::").next().unwrap_or("").to_string();
                let Some(inner) = struct_fields(ctx, &ty) else { return };
                fields = inner;
            }
            _ => return,
        }
        let ty_of = |n: &str| fields.iter().find(|(f, _)| f == n).map(|(_, t)| t.clone());
        if let (Some(expected), Some(actual)) = (ty_of(name), ty_of(used))
            && expected == actual
        {
            ctx.report(node, message("S4275"));
        }
    }
}

/// The only expression of a block: no statements, just a tail. (The grammar wraps a block-like
/// tail such as `unsafe { .. }` in an `expression_statement` without `;`.)
fn single_expr(block: Nd<'_>) -> Option<Nd<'_>> {
    let items = block_items(block);
    let [only] = items.as_slice() else { return None };
    if only.kind() == "expression_statement" {
        let has_semi = only.child(only.child_count().checked_sub(1)?).is_some_and(|c| c.kind() == ";");
        return if has_semi { None } else { statement_expr(*only) };
    }
    block_tail(block).filter(|t| t.id() == only.id())
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn misnamed_getters() {
        check(
            "S4275",
            r#"
struct A { a: String, b: String, c: u8, inner: B }
struct B { x: u8, y: u8 }
impl A {
    fn a(&self) -> &String { // Noncompliant {{Access the expected field of the getter.}}
        &self.b
    }
    fn a_mut(&mut self) -> &mut String { // Noncompliant
        &mut self.b
    }
    fn c(&self) -> u8 {
        self.c
    }
    fn b(&self) -> &String { &self.a } // Noncompliant
    fn b_ok(&self) -> &String { &self.a }
    unsafe fn a_unchecked(&self) -> &String { // Noncompliant
        unsafe { &self.b }
    }
    fn into_a(self) -> String { self.b }
    fn a2(self) -> String {
        self.b
    }
    fn x(&self) -> u8 { self.inner.y } // Noncompliant
    fn a3(&self) -> &String {
        let _ = 1;
        &self.b
    }
    fn c_mut(&mut self) -> &mut String { &mut self.b }
    fn a_ref(&mut self) -> &mut String { &mut self.b }
    fn b4(self: &Self) -> &String { &self.a }
    fn b5(&self, z: u8) -> &String { &self.a }
    fn b6(&self) -> &String { &other.a }
}
struct C(u8, u8);
impl C {
    fn first(&self) -> u8 { self.1 }
}
trait Get { fn a(&self) -> &String; fn b(&self) -> &String { &self.a } }
impl Get for A {
    fn a(&self) -> &String { &self.b } // Noncompliant
}
struct D { a: u8, b: u16 }
impl D {
    fn a(&self) -> u16 { self.b }
}
struct G<T> { a: T, b: T }
impl<T> G<T> {
    fn a(&self) -> &T { &self.b } // Noncompliant
}
impl Unknown {
    fn a(&self) -> &T { &self.b }
}
"#,
        );
    }
}
