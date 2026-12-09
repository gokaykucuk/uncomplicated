//! Local bindings and simple type inference, found lexically: what a name refers to inside a
//! function (a `let` earlier in an enclosing block, a pattern of an enclosing `if let`, `while
//! let`, `match` arm, `for` or closure, or a parameter), and the type of an expression when the
//! syntax alone tells it. Shadowing is respected; macros are opaque. When unsure: `None`.

use tree_sitter::Node;

use crate::Ctx;
use crate::helpers::{call_path, last_segment, literal_suffix, macro_name, method_call, named, strip_parens};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingKind {
    Param,
    ClosureParam,
    Let,
    /// `if let`, `while let`, `match` arm or `for` pattern.
    Pattern,
}

#[derive(Debug, Clone, Copy)]
pub struct Binding<'t> {
    pub kind: BindingKind,
    /// The identifier in the pattern.
    pub name: Node<'t>,
    /// `let_declaration`, `parameter`, the closure, or the node owning the pattern.
    pub decl: Node<'t>,
    /// Declared type, when the binding is the whole pattern (`let x: T`, `x: T`).
    pub ty: Option<Node<'t>>,
    /// Initializer, when the binding is the whole pattern of a `let`.
    pub init: Option<Node<'t>>,
    pub mutable: bool,
}

/// Identifiers a pattern binds (`Some(x)` binds `x`, `Foo { a, b: c }` binds `a` and `c`).
pub fn pattern_bindings<'t>(ctx: &Ctx<'t>, pattern: Node<'t>) -> Vec<Node<'t>> {
    let mut out = Vec::new();
    collect_bindings(ctx, pattern, &mut out);
    out
}

fn collect_bindings<'t>(ctx: &Ctx<'t>, n: Node<'t>, out: &mut Vec<Node<'t>>) {
    match n.kind() {
        "identifier" => {
            // A lone capitalized identifier is usually a unit variant or constant, not a binding.
            let t = ctx.text(n);
            if !t.starts_with(|c: char| c.is_uppercase()) {
                out.push(n);
            }
        }
        "shorthand_field_identifier" => out.push(n),
        "scoped_identifier" | "type_identifier" | "scoped_type_identifier" | "generic_type" => {}
        "tuple_struct_pattern" | "struct_pattern" => {
            let ty = n.child_by_field_name("type");
            for c in named(n) {
                if Some(c) != ty {
                    collect_bindings(ctx, c, out);
                }
            }
        }
        "field_pattern" => {
            // `b: c` binds `c`; `ref mut b` / `b` bind `b`.
            match n.child_by_field_name("pattern") {
                Some(p) => collect_bindings(ctx, p, out),
                None => {
                    if let Some(name) = n.child_by_field_name("name") {
                        out.push(name);
                    }
                }
            }
        }
        _ => {
            for c in named(n) {
                collect_bindings(ctx, c, out);
            }
        }
    }
}

fn binds<'t>(ctx: &Ctx<'t>, pattern: Node<'t>, name: &str) -> Option<Node<'t>> {
    pattern_bindings(ctx, pattern).into_iter().rev().find(|b| ctx.text(*b) == name)
}

fn has_mut(n: Node<'_>) -> bool {
    let mut c = n.walk();
    n.children(&mut c).any(|ch| ch.kind() == "mutable_specifier")
}

fn is_mut_binding(ctx: &Ctx<'_>, name: Node<'_>, decl: Node<'_>) -> bool {
    if has_mut(decl) {
        return true;
    }
    ctx.parent(name).is_some_and(|p| p.kind() == "mut_pattern" || (p.kind() == "ref_pattern" && has_mut(p)))
}

fn let_binding<'t>(ctx: &Ctx<'t>, decl: Node<'t>, name: &str) -> Option<Binding<'t>> {
    let pattern = decl.child_by_field_name("pattern")?;
    let id = binds(ctx, pattern, name)?;
    let whole = matches!(strip_mut(pattern).kind(), "identifier");
    Some(Binding {
        kind: BindingKind::Let,
        name: id,
        decl,
        ty: if whole { decl.child_by_field_name("type") } else { None },
        init: if whole { decl.child_by_field_name("value") } else { None },
        mutable: is_mut_binding(ctx, id, decl),
    })
}

fn strip_mut(p: Node<'_>) -> Node<'_> {
    if p.kind() == "mut_pattern" { p.named_child(0).unwrap_or(p) } else { p }
}

fn contains(outer: Node<'_>, inner: Node<'_>) -> bool {
    outer.start_byte() <= inner.start_byte() && inner.end_byte() <= outer.end_byte()
}

/// The binding `name` refers to at `at`, searching enclosing scopes up to the function item.
pub fn lookup<'t>(ctx: &Ctx<'t>, name: &str, at: Node<'t>) -> Option<Binding<'t>> {
    let mut child = at;
    for anc in ctx.ancestors(at) {
        match anc.kind() {
            "block" => {
                let mut found = None;
                for s in named(anc) {
                    if s.start_byte() >= child.start_byte() {
                        break;
                    }
                    if s.kind() == "let_declaration"
                        && let Some(b) = let_binding(ctx, s, name)
                    {
                        found = Some(b);
                    }
                }
                if found.is_some() {
                    return found;
                }
            }
            "let_declaration" => {
                // `let x = x + 1;`: the initializer sees the outer `x`.
            }
            "if_expression" | "while_expression" => {
                let in_body =
                    ["consequence", "body"].iter().any(|f| anc.child_by_field_name(f).is_some_and(|b| contains(b, at)));
                if in_body && let Some(cond) = anc.child_by_field_name("condition") {
                    for d in std::iter::once(cond).chain(ctx.descendants(cond)) {
                        if d.kind() == "let_condition"
                            && let Some(p) = d.child_by_field_name("pattern")
                            && let Some(id) = binds(ctx, p, name)
                        {
                            return Some(Binding {
                                kind: BindingKind::Pattern,
                                name: id,
                                decl: d,
                                ty: None,
                                init: d.child_by_field_name("value"),
                                mutable: is_mut_binding(ctx, id, d),
                            });
                        }
                    }
                }
            }
            "match_arm" => {
                if let Some(p) = anc.child_by_field_name("pattern")
                    && !contains(p, at)
                    && let Some(id) = binds(ctx, p, name)
                {
                    return Some(Binding {
                        kind: BindingKind::Pattern,
                        name: id,
                        decl: anc,
                        ty: None,
                        init: None,
                        mutable: is_mut_binding(ctx, id, anc),
                    });
                }
            }
            "for_expression" => {
                if anc.child_by_field_name("body").is_some_and(|b| contains(b, at))
                    && let Some(p) = anc.child_by_field_name("pattern")
                    && let Some(id) = binds(ctx, p, name)
                {
                    return Some(Binding {
                        kind: BindingKind::Pattern,
                        name: id,
                        decl: anc,
                        ty: None,
                        init: None,
                        mutable: is_mut_binding(ctx, id, anc),
                    });
                }
            }
            "closure_expression" | "function_item" => {
                let closure = anc.kind() == "closure_expression";
                if let Some(ps) = anc.child_by_field_name("parameters") {
                    for p in named(ps) {
                        let (pat, ty) = match p.kind() {
                            "parameter" => (p.child_by_field_name("pattern"), p.child_by_field_name("type")),
                            _ => (Some(p), None),
                        };
                        if let Some(pat) = pat
                            && let Some(id) = binds(ctx, pat, name)
                        {
                            let whole = strip_mut(pat).kind() == "identifier";
                            return Some(Binding {
                                kind: if closure { BindingKind::ClosureParam } else { BindingKind::Param },
                                name: id,
                                decl: p,
                                ty: if whole { ty } else { None },
                                init: None,
                                mutable: is_mut_binding(ctx, id, p),
                            });
                        }
                    }
                }
                if !closure {
                    return None;
                }
            }
            _ => {}
        }
        child = anc;
    }
    None
}

/// The binding an identifier expression refers to.
pub fn binding_of<'t>(ctx: &Ctx<'t>, ident: Node<'t>) -> Option<Binding<'t>> {
    (ident.kind() == "identifier").then(|| lookup(ctx, ctx.text(ident), ident))?
}

/// Type of an expression when the syntax tells it, as normalized text (`String`, `u8`, `&str`,
/// `Vec`, `f64` for a suffixed float...): suffixed literals, string literals, casts, well-known
/// constructors (`String::new()`, `format!`, `vec![]`), `to_string()`/`to_owned()` on strings,
/// and identifiers bound to something typed or with an inferable initializer.
pub fn infer_type(ctx: &Ctx<'_>, e: Node<'_>) -> Option<String> {
    infer(ctx, e, 0)
}

fn type_text(ctx: &Ctx<'_>, t: Node<'_>) -> String {
    let s: String = ctx.text(t).chars().filter(|c| !c.is_whitespace()).collect();
    // `std::string::String` → `String`; keep references and generics.
    match t.kind() {
        "scoped_type_identifier" => last_segment(&s).to_string(),
        "generic_type" => {
            let base = t.child_by_field_name("type").map(|b| ctx.text(b)).unwrap_or("");
            last_segment(base).to_string()
        }
        _ => s,
    }
}

fn infer(ctx: &Ctx<'_>, e: Node<'_>, depth: u32) -> Option<String> {
    if depth > 4 {
        return None;
    }
    let e = strip_parens(e);
    match e.kind() {
        "integer_literal" | "float_literal" => literal_suffix(ctx, e).map(str::to_string),
        "string_literal" | "raw_string_literal" => {
            let t = ctx.text(e);
            Some(if t.starts_with('b') {
                "&[u8]".into()
            } else if t.starts_with('c') {
                "&CStr".into()
            } else {
                "&str".into()
            })
        }
        "char_literal" => Some(if ctx.text(e).starts_with('b') { "u8".into() } else { "char".into() }),
        "boolean_literal" => Some("bool".into()),
        "type_cast_expression" => e.child_by_field_name("type").map(|t| type_text(ctx, t)),
        "reference_expression" => {
            let inner = e.child_by_field_name("value")?;
            infer(ctx, inner, depth + 1).map(|t| format!("&{t}"))
        }
        "macro_invocation" => match macro_name(ctx, e)? {
            "format" => Some("String".into()),
            "vec" => Some("Vec".into()),
            _ => None,
        },
        "call_expression" => {
            if let Some(p) = call_path(ctx, e) {
                return match p.as_str() {
                    "std::string::String::new" | "std::string::String::from" | "std::string::String::with_capacity" => {
                        Some("String".into())
                    }
                    "std::vec::Vec::new" | "std::vec::Vec::with_capacity" => Some("Vec".into()),
                    _ => None,
                };
            }
            let m = method_call(ctx, e)?;
            match m.name {
                "to_string" if m.args.is_empty() => Some("String".into()),
                "to_owned" | "into" if m.args.is_empty() => {
                    let recv = infer(ctx, m.receiver, depth + 1)?;
                    (recv == "&str" && m.name == "to_owned").then(|| "String".into())
                }
                "clone" if m.args.is_empty() => {
                    infer(ctx, m.receiver, depth + 1).map(|t| t.trim_start_matches('&').to_string())
                }
                _ => None,
            }
        }
        "identifier" => {
            let b = binding_of(ctx, e)?;
            if let Some(t) = b.ty {
                return Some(type_text(ctx, t));
            }
            // Only a `let` whose pattern is the binding itself: `if let Some(x) = e` or
            // `let (a, b) = e` don't give `x` or `a` the type of `e`.
            let direct = b.kind == BindingKind::Let
                && b.name.parent().is_some_and(|p| {
                    p.kind() == "let_declaration"
                        || (p.kind() == "mut_pattern" && p.parent().is_some_and(|g| g.kind() == "let_declaration"))
                });
            b.init.filter(|_| direct).and_then(|i| infer(ctx, i, depth + 1))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::with_ctx;

    use super::*;

    #[test]
    fn lookups() {
        with_ctx(
            "fn f(a: u32, mut b: String) { let c = String::new(); let d: &str = \"x\"; if let Some(e) = g() { use_(a, b, c, d, e); } let a = 1u8; use_(a); let s = c.clone(); s; }",
            |ctx| {
                let ids: Vec<_> = ctx.nodes.iter().filter(|n| n.kind() == "identifier").copied().collect();
                let types: Vec<(String, Option<String>)> = ids
                    .iter()
                    .filter(|n| {
                        ctx.parent(**n).is_some_and(|p| p.kind() == "arguments" || p.kind() == "expression_statement")
                    })
                    .map(|n| (ctx.text(*n).to_string(), infer_type(ctx, *n)))
                    .collect();
                assert_eq!(
                    types,
                    vec![
                        ("a".into(), Some("u32".into())),
                        ("b".into(), Some("String".into())),
                        ("c".into(), Some("String".into())),
                        ("d".into(), Some("&str".into())),
                        ("e".into(), None),
                        ("a".into(), Some("u8".into())),
                        ("s".into(), Some("String".into())),
                    ]
                );
                let b = ids.iter().find(|n| ctx.text(**n) == "b").unwrap();
                assert!(binding_of(ctx, *b).is_none_or(|b| b.kind == BindingKind::Param));
            },
        );
    }
}
