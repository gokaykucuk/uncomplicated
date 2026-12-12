//! "to_string()" should never be called on a String value (Clippy `string_to_string`, as last
//! implemented before its deprecation in Clippy 1.91).
//!
//! `s.to_string()` where `s` is known to be a `String` (or a reference to one): a typed binding
//! or parameter, a `String` constructor, `format!`, a `to_string()` result, a field of a struct
//! declared in the file. When the call is the body of a closure passed to `map`, Clippy points
//! at the `map(..)` call (suggesting `cloned()`); so does `map(String::to_string)` on an
//! iterator, an `Option` or a `Result`.
use crate::helpers_std::{Std, closure_value, expr_std, is_iterator, is_option_or_result};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

fn is_string(ctx: &Ctx<'_>, e: Nd<'_>) -> bool {
    expr_std(ctx, e).is_some_and(|t| t.std == Std::String)
}

/// Span of `map(..)` in `recv.map(..)`: from the method name to the end of the call.
fn map_span(m: &MethodCall<'_>) -> Span {
    Span::new(m.name_node.start_byte() as u32, m.call.end_byte() as u32)
}

/// The `map` call a closure whose body is `call` is passed to.
fn enclosing_map<'t>(ctx: &Ctx<'t>, call: Nd<'t>) -> Option<MethodCall<'t>> {
    let closure = ctx.ancestors(call).find(|a| !matches!(a.kind(), "block" | "parenthesized_expression"))?;
    if closure.kind() != "closure_expression" || closure_value(closure.child_by_field_name("body")?) != call {
        return None;
    }
    let args = ctx.parent(closure).filter(|p| p.kind() == "arguments")?;
    let m = method_call(ctx, ctx.parent(args)?)?;
    (m.name == "map" && m.args.len() == 1).then_some(m)
}

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["call_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let Some(m) = method_call(ctx, node) else { return };
        if m.name == "to_string" && m.args.is_empty() && m.turbofish.is_none() {
            if !is_string(ctx, m.receiver) {
                return;
            }
            match enclosing_map(ctx, node) {
                Some(map) => ctx.report_span(map_span(&map), message("S1858")),
                None => ctx.report(node, message("S1858")),
            }
            return;
        }
        // `.map(String::to_string)` on an iterator, an `Option` or a `Result`.
        if m.name == "map"
            && m.args.len() == 1
            && matches!(m.args[0].kind(), "scoped_identifier")
            && let Some(name) = m.args[0].child_by_field_name("name")
            && ctx.text(name) == "to_string"
            && let Some(path) = m.args[0].child_by_field_name("path")
            && matches!(path.kind(), "identifier" | "scoped_identifier")
            && is_std(&resolve(ctx, &path_text(ctx, path)), "string::String")
            && (is_iterator(ctx, m.receiver) || is_option_or_result(ctx, m.receiver))
        {
            ctx.report_span(map_span(&m), message("S1858"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn string_to_string() {
        check(
            "S1858",
            r#"
struct User {
    name: String,
    id: u32,
}

impl User {
    fn label(&self) -> String {
        self.name.to_string() // Noncompliant
    }
    fn id(&self) -> String {
        self.id.to_string()
    }
}

fn f(s: String, r: &String, rr: &&String, st: &str, v: Vec<String>, o: Option<String>) {
    let a = s.to_string(); // Noncompliant {{Remove the redundant `to_string()` call, or clone the string.}}
    let b = r.to_string(); // Noncompliant
    let c = rr.to_string(); // Noncompliant
    let e = String::from("x").to_string(); // Noncompliant
    let f = format!("{}", 1).to_string(); // Noncompliant
    let j = st.to_owned().to_string(); // Noncompliant
    let k = s.clone().to_string(); // Noncompliant
    let l = (&s).to_string(); // Noncompliant
    let m = s // Noncompliant
        .to_string();
    let t = 1.to_string().to_string(); // Noncompliant
    let u = v[0].to_string(); // Noncompliant
    let g = v
        .iter()
        .map(|x: &String| x.to_string()) // Noncompliant
        .count();
    let i = v.iter().map(String::to_string).count(); // Noncompliant
    let w = o.as_ref().map(String::to_string); // Noncompliant
    let x = o.as_ref().map(|_| { s.to_string() }); // Noncompliant
}

fn ok(st: &str, c: std::borrow::Cow<str>, x: Thing, v: Vec<String>) {
    let d = st.to_string();
    let n = ToString::to_string(&st);
    let p = String::from_utf8_lossy(b"x").to_string();
    let q = c.to_string();
    let y = x.to_string();
    let z = x.map(String::to_string);
    let h = v.iter().map(|x| x.to_string()).count(); // the closure parameter's type is unknown
}
"#,
        );
    }
}
