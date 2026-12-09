//! `Stdin::read_line` results should be trimmed before use (`clippy::read_line_without_trim`).
//!
//! After `stdin.read_line(&mut s)` on a `Stdin` value, the first use of `s` is
//! `s.parse::<T>()` with `T` an integer, float or `bool` (from the turbofish or the `let` type),
//! `s.ends_with("lit")` or `s == "lit"` with a literal that doesn't end with a newline.
use crate::helpers_api::{evident_type, method_name};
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
        if method_name(ctx, node) != Some("read_line") {
            return;
        }
        let Some(m) = method_call(ctx, node) else { return };
        if m.args.len() != 1 {
            return;
        }
        // `Stdin` itself, not a reference to it or a `StdinLock`.
        if !evident_type(ctx, m.receiver).is_some_and(|t| t.is(&["std::io::Stdin"]) && !t.by_ref) {
            return;
        }
        let mut arg = strip_parens(m.args[0]);
        while arg.kind() == "reference_expression" {
            let Some(v) = arg.child_by_field_name("value") else { return };
            arg = strip_parens(v);
        }
        if arg.kind() != "identifier" {
            return;
        }
        let Some(binding) = scope::binding_of(ctx, arg) else { return };
        let Some(first) = first_mention_after(ctx, node, ctx.text(arg)) else { return };
        // A mention in a macro or a different variable of the same name ends the search.
        if first.kind() != "identifier" || scope::binding_of(ctx, first).is_none_or(|b| b.name != binding.name) {
            return;
        }
        let Some(parent) = ctx.parent(first) else { return };
        match parent.kind() {
            "field_expression" => {
                let mut call = ctx.parent(parent);
                if call.is_some_and(|c| c.kind() == "generic_function") {
                    call = call.and_then(|c| ctx.parent(c));
                }
                let Some(use_) = call.and_then(|c| method_call(ctx, c)) else { return };
                if use_.receiver != first {
                    return;
                }
                match use_.name {
                    "parse" if use_.args.is_empty() && parse_target(ctx, &use_).is_some_and(fails_on_newline) => {
                        let s = Span::new(use_.name_node.start_byte() as u32, use_.call.end_byte() as u32);
                        ctx.report_span(s, message("S7441"));
                    }
                    "ends_with" if use_.args.len() == 1 && is_str_without_newline(ctx, use_.args[0]) => {
                        ctx.report(use_.call, message("S7441"));
                    }
                    _ => {}
                }
            }
            "binary_expression" => {
                if binary_op(parent) == Some("==")
                    && let Some((l, r)) = operands(parent)
                    && (is_str_without_newline(ctx, l) || is_str_without_newline(ctx, r))
                {
                    ctx.report(parent, message("S7441"));
                }
            }
            _ => {}
        }
    }
}

/// The first mention of `name` after `call`, in the enclosing function: an identifier, a struct
/// shorthand, a macro token or an inline format argument (`"{name}"` in a macro).
fn first_mention_after<'t>(ctx: &Ctx<'t>, call: Nd<'t>, name: &str) -> Option<Nd<'t>> {
    let end = ctx.enclosing_fn_item(call).map_or(ctx.src.len(), |f| f.end_byte());
    let from = ctx.idx(call)? as usize + 1;
    let (inline, inline_fmt) = (format!("{{{name}}}"), format!("{{{name}:"));
    ctx.nodes[from..]
        .iter()
        .skip_while(|n| n.start_byte() < call.end_byte())
        .take_while(|n| n.start_byte() < end)
        .find(|n| match n.kind() {
            "identifier" | "shorthand_field_identifier" => ctx.text(**n) == name,
            "string_literal" | "raw_string_literal" => {
                let t = ctx.text(**n);
                ctx.parent(**n).is_some_and(|p| p.kind() == "token_tree")
                    && (t.contains(&inline) || t.contains(&inline_fmt))
            }
            _ => false,
        })
        .copied()
}

/// Type `parse` produces: the turbofish, or the declared type of the `let` it initializes
/// (through `?`, `unwrap`-like calls and `ok()`).
fn parse_target<'t>(ctx: &Ctx<'t>, parse: &MethodCall<'t>) -> Option<&'t str> {
    if let Some(tf) = parse.turbofish {
        return type_args(tf).first().map(|t| ctx.text(*t));
    }
    #[derive(PartialEq)]
    enum Wrap {
        Result,
        Option,
        Value,
    }
    let mut wrap = Wrap::Result;
    let mut e = parse.call;
    loop {
        let p = ctx.parent(e)?;
        match p.kind() {
            "parenthesized_expression" => {}
            "try_expression" if wrap == Wrap::Result => wrap = Wrap::Value,
            "field_expression" if wrap == Wrap::Result => {
                let call = ctx.parent(p)?;
                let m = method_call(ctx, call)?;
                if m.receiver != e {
                    return None;
                }
                wrap = match m.name {
                    "unwrap" | "expect" | "unwrap_or" | "unwrap_or_default" | "unwrap_or_else" => Wrap::Value,
                    "ok" if m.args.is_empty() => Wrap::Option,
                    _ => return None,
                };
                e = call;
                continue;
            }
            "let_declaration" if p.child_by_field_name("value") == Some(e) => {
                let ty = p.child_by_field_name("type")?;
                return match wrap {
                    Wrap::Value => Some(ctx.text(ty)),
                    Wrap::Result | Wrap::Option => {
                        let want = if wrap == Wrap::Result { "Result" } else { "Option" };
                        if ty.kind() != "generic_type" || type_name(ctx, ty) != want {
                            return None;
                        }
                        type_args(ty.child_by_field_name("type_arguments")?).first().map(|t| ctx.text(*t))
                    }
                };
            }
            _ => return None,
        }
        e = p;
    }
}

/// Integers, floats and `bool` never parse from a string ending with a newline.
fn fails_on_newline(ty: &str) -> bool {
    INT_TYPES.contains(&ty) || FLOAT_TYPES.contains(&ty) || ty == "bool"
}

/// A string literal (not a byte string) that doesn't end with `\n`.
fn is_str_without_newline(ctx: &Ctx<'_>, e: Nd<'_>) -> bool {
    matches!(e.kind(), "string_literal" | "raw_string_literal")
        && matches!(ctx.text(e).as_bytes().first(), Some(b'"' | b'r'))
        && string_value(ctx, e).is_some_and(|v| !v.ends_with('\n'))
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn read_line_without_trim() {
        check(
            "S7441",
            r#"
use std::io::{self, BufRead, Stdin};

fn a() {
    let mut input = String::new();
    std::io::stdin().read_line(&mut input).expect("x");
    let num: i32 = input.parse().expect("Not a number!"); // Noncompliant {{Always trim the trailing newline when using `Stdin::read_line`.}}
}
fn b() {
    let mut s = String::new();
    io::stdin().read_line(&mut s).unwrap();
    let n = s.parse::<u8>(); // Noncompliant
}
fn c() {
    let mut s = String::new();
    let stdin = io::stdin();
    stdin.read_line(&mut s).unwrap();
    if s == "yes" {} // Noncompliant
}
fn d(stdin: Stdin) {
    let mut s = String::new();
    stdin.read_line(&mut s).unwrap();
    if s.ends_with("x") {} // Noncompliant
}
fn e() {
    let mut s = String::new();
    io::stdin().read_line(&mut s).unwrap();
    if "yes" == s {} // Noncompliant
}
fn f() -> Result<(), Box<dyn std::error::Error>> {
    let mut s = String::new();
    io::stdin().read_line(&mut s)?;
    let n: bool = s.parse()?; // Noncompliant
    loop {
        s.clear();
        io::stdin().read_line(&mut s)?;
        let k: usize = s.parse().unwrap_or(0); // Noncompliant
    }
}
fn g() {
    let mut s = String::new();
    io::stdin().read_line(&mut s).unwrap();
    let x: Option<i32> = s.parse().ok(); // Noncompliant
}
fn h() {
    let mut s = String::new();
    if io::stdin().read_line(&mut s).is_ok() && s.parse::<f64>().is_ok() {} // Noncompliant
}
fn i() {
    let mut s = String::new();
    io::stdin().read_line(&mut s).unwrap();
    let r: Result<u64, _> = s.parse(); // Noncompliant
}

fn ok_reference(stdin: &Stdin) {
    let mut s = String::new();
    stdin.read_line(&mut s).unwrap(); // a reference to `Stdin`: Clippy doesn't check it
    if s.ends_with("x") {}
}
fn ok_lock() {
    let mut s = String::new();
    io::stdin().lock().read_line(&mut s).unwrap(); // `StdinLock`
    let n: i32 = s.parse().unwrap();
}
fn ok_first_use_is_other() {
    let mut s = String::new();
    io::stdin().read_line(&mut s).unwrap();
    let t: String = s.parse().unwrap();
    let m: f64 = s.parse().unwrap(); // not the first use
}
fn ok_macro_use() {
    let mut s = String::new();
    io::stdin().read_line(&mut s).unwrap();
    println!("{s}");
    let n: i32 = s.parse().unwrap();
}
fn ok_trimmed() {
    let mut s = String::new();
    io::stdin().read_line(&mut s).unwrap();
    let n: i32 = s.trim().parse().unwrap();
}
fn ok_pop() {
    let mut s = String::new();
    io::stdin().read_line(&mut s).unwrap();
    s.pop();
    let n: i32 = s.parse().unwrap();
}
fn ok_newline_literal() {
    let mut s = String::new();
    io::stdin().read_line(&mut s).unwrap();
    if s == "yes\n" {}
}
fn ok_not_equal() {
    let mut s = String::new();
    io::stdin().read_line(&mut s).unwrap();
    if s != "no" {}
}
fn ok_unknown_type() {
    let mut s = String::new();
    io::stdin().read_line(&mut s).unwrap();
    let n: Id = s.parse().unwrap();
}
fn ok_shadowed() {
    let mut s = String::new();
    io::stdin().read_line(&mut s).unwrap();
    let s = s.trim();
    let n: i32 = s.parse().unwrap();
}
fn ok_struct_shorthand() {
    let mut s = String::new();
    io::stdin().read_line(&mut s).unwrap();
    let t = T { s };
    let n: i32 = s.parse().unwrap();
}
fn ok_other_reader(r: &mut impl BufRead) {
    let mut s = String::new();
    r.read_line(&mut s).unwrap();
    let n: i32 = s.parse().unwrap();
}
"#,
        );
    }
}
